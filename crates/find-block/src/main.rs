use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use clap::Parser;
use solana_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcBlockConfig;
use solana_sdk::{
    clock::Slot,
    commitment_config::{CommitmentConfig, CommitmentLevel},
    reward_type::RewardType,
};

const SLOTS_PER_SECOND: f64 = 2.5;

#[derive(Parser)]
#[command(name = "find-block")]
#[command(about = "Find the Solana block closest to a given timestamp")]
#[command(version)]
struct Cli {
    /// Timestamp to search for. Accepts:
    /// - Unix timestamp (seconds): 1705329000
    /// - ISO 8601: 2024-01-15T14:30:00Z
    /// - Date time: "2024-01-15 14:30:00"
    /// - Relative: "1 hour ago", "2 days ago"
    #[arg(value_name = "TIMESTAMP")]
    timestamp: String,

    /// RPC endpoint URL
    #[arg(short, long, env = "RPC_URL")]
    rpc_url: String,

    /// Output as JSON
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(serde::Serialize)]
struct BlockResult {
    slot: Slot,
    block_time: i64,
    block_time_utc: String,
    target_time: i64,
    target_time_utc: String,
    delta_seconds: i64,
    leader: Option<String>,
    epoch: u64,
    slot_in_epoch: u64,
    slots_in_epoch: u64,
    epoch_progress_percent: f64,
}

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    let target_timestamp = parse_timestamp(&cli.timestamp)?;
    let client = RpcClient::new_with_timeout_and_commitment(
        &cli.rpc_url,
        Duration::from_secs(30),
        CommitmentConfig { commitment: CommitmentLevel::Finalized },
    );

    let result = find_block_by_timestamp(&client, target_timestamp)?;

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        print_result(&result);
    }

    Ok(())
}

fn parse_timestamp(input: &str) -> Result<i64> {
    let input = input.trim();

    // Try unix timestamp (seconds)
    if let Ok(ts) = input.parse::<i64>() {
        return Ok(ts);
    }

    // Try relative time with humantime (e.g., "1 hour ago", "2 days ago")
    if input.ends_with(" ago") {
        let duration_str = input.trim_end_matches(" ago");
        if let Ok(duration) = humantime::parse_duration(duration_str) {
            let now = Utc::now().timestamp();
            return Ok(now - duration.as_secs() as i64);
        }
    }

    // Try humantime duration from now
    if let Ok(duration) = humantime::parse_duration(input) {
        let now = Utc::now().timestamp();
        return Ok(now - duration.as_secs() as i64);
    }

    // Try ISO 8601 with timezone
    if let Ok(dt) = DateTime::parse_from_rfc3339(input) {
        return Ok(dt.timestamp());
    }

    // Try ISO 8601 without timezone (assume UTC)
    if let Ok(dt) = NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M:%S") {
        return Ok(Utc.from_utc_datetime(&dt).timestamp());
    }

    // Try common date-time format
    if let Ok(dt) = NaiveDateTime::parse_from_str(input, "%Y-%m-%d %H:%M:%S") {
        return Ok(Utc.from_utc_datetime(&dt).timestamp());
    }

    // Try "Dec 19, 2025 2:20:12 AM" format (12-hour with AM/PM)
    if let Ok(dt) = NaiveDateTime::parse_from_str(input, "%b %d, %Y %I:%M:%S %p") {
        return Ok(Utc.from_utc_datetime(&dt).timestamp());
    }

    // Try date only (midnight UTC)
    if let Ok(date) = chrono::NaiveDate::parse_from_str(input, "%Y-%m-%d") {
        let dt = date.and_hms_opt(0, 0, 0).unwrap();
        return Ok(Utc.from_utc_datetime(&dt).timestamp());
    }

    bail!(
        "Could not parse timestamp: '{}'\n\
         Supported formats:\n\
         - Unix timestamp: 1705329000\n\
         - ISO 8601: 2024-01-15T14:30:00Z\n\
         - Date time: \"2024-01-15 14:30:00\"\n\
         - US format: \"Dec 19, 2025 2:20:12 AM\"\n\
         - Relative: \"1h ago\", \"2 days ago\"",
        input
    )
}

fn find_block_by_timestamp(client: &RpcClient, target: i64) -> Result<BlockResult> {
    let now = Utc::now().timestamp();
    if target > now {
        bail!("Target timestamp {} is in the future", target);
    }

    // Get current slot and its timestamp to calibrate
    let latest_slot = client.get_slot().context("Failed to get latest slot")?;
    let latest_time = get_block_time(client, latest_slot)?
        .ok_or_else(|| anyhow!("Could not get time for latest slot"))?;

    if target > latest_time {
        bail!(
            "Target timestamp {} is after the latest finalized block time {}",
            target,
            latest_time
        );
    }

    // Get first available slot to establish lower bound
    let first_slot =
        client.get_first_available_block().context("Failed to get first available block")?;
    let first_time = get_block_time(client, first_slot)?;

    if let Some(ft) = first_time {
        if target < ft {
            bail!(
                "Target timestamp {} is before the first available block at {} (slot {})",
                format_timestamp(target),
                format_timestamp(ft),
                first_slot
            );
        }
    }

    // Estimate starting slot using average slot time
    let time_delta = latest_time - target;
    let estimated_slot_delta = (time_delta as f64 * SLOTS_PER_SECOND) as u64;
    let estimated_slot = latest_slot.saturating_sub(estimated_slot_delta);

    // Binary search to find the closest slot
    let found_slot = binary_search_slot(client, first_slot, latest_slot, estimated_slot, target)?;

    // Get block details
    let block_time = get_block_time(client, found_slot)?
        .ok_or_else(|| anyhow!("Could not get block time for found slot"))?;

    // Get leader for this slot
    let leader = get_slot_leader(client, found_slot)?;

    // Get epoch info
    let epoch_schedule = client.get_epoch_schedule()?;
    let epoch = epoch_schedule.get_epoch(found_slot);
    let first_slot_in_epoch = epoch_schedule.get_first_slot_in_epoch(epoch);
    let slot_in_epoch = found_slot - first_slot_in_epoch;
    let slots_in_epoch = epoch_schedule.get_slots_in_epoch(epoch);
    let epoch_progress = (slot_in_epoch as f64 / slots_in_epoch as f64) * 100.0;

    Ok(BlockResult {
        slot: found_slot,
        block_time,
        block_time_utc: format_timestamp(block_time),
        target_time: target,
        target_time_utc: format_timestamp(target),
        delta_seconds: block_time - target,
        leader,
        epoch,
        slot_in_epoch,
        slots_in_epoch,
        epoch_progress_percent: (epoch_progress * 100.0).round() / 100.0,
    })
}

fn binary_search_slot(
    client: &RpcClient,
    mut low: Slot,
    mut high: Slot,
    estimate: Slot,
    target: i64,
) -> Result<Slot> {
    // Start near our estimate
    let mut current = estimate.clamp(low, high);

    // Refine estimate first by checking actual time
    if let Some(est_time) = get_block_time(client, current)? {
        let diff = est_time - target;
        let slot_adjustment = (diff as f64 * SLOTS_PER_SECOND) as i64;
        current = (current as i64 - slot_adjustment).max(low as i64) as u64;
        current = current.min(high);
    }

    let mut best_slot = current;
    let mut best_diff = i64::MAX;
    let mut iterations = 0;
    const MAX_ITERATIONS: u32 = 50;

    while low <= high && iterations < MAX_ITERATIONS {
        iterations += 1;
        let mid = low + (high - low) / 2;

        let Some(mid_time) = get_block_time(client, mid)? else {
            // Slot was skipped, try to find a nearby valid slot
            if let Some((valid_slot, valid_time)) = find_nearby_valid_slot(client, mid, low, high)?
            {
                let diff = (valid_time - target).abs();
                if diff < best_diff {
                    best_diff = diff;
                    best_slot = valid_slot;
                }

                if valid_time < target {
                    low = valid_slot + 1;
                } else {
                    high = valid_slot.saturating_sub(1);
                }
            } else {
                break;
            }
            continue;
        };

        let diff = (mid_time - target).abs();
        if diff < best_diff {
            best_diff = diff;
            best_slot = mid;
        }

        // Found exact match
        if mid_time == target {
            return Ok(mid);
        }

        if mid_time < target {
            low = mid + 1;
        } else {
            high = mid.saturating_sub(1);
        }

        // If we're within 1 second, we're close enough - refine linearly
        if diff <= 1 {
            return refine_search(client, best_slot, target, best_diff);
        }
    }

    // Final refinement
    refine_search(client, best_slot, target, best_diff)
}

fn find_nearby_valid_slot(
    client: &RpcClient,
    slot: Slot,
    low: Slot,
    high: Slot,
) -> Result<Option<(Slot, i64)>> {
    // Search nearby slots for a valid one
    for offset in 1..=10 {
        // Try slot + offset
        if slot + offset <= high {
            if let Some(time) = get_block_time(client, slot + offset)? {
                return Ok(Some((slot + offset, time)));
            }
        }
        // Try slot - offset
        if slot >= offset && slot - offset >= low {
            if let Some(time) = get_block_time(client, slot - offset)? {
                return Ok(Some((slot - offset, time)));
            }
        }
    }
    Ok(None)
}

fn refine_search(client: &RpcClient, slot: Slot, target: i64, mut best_diff: i64) -> Result<Slot> {
    let mut best_slot = slot;

    // Check a few slots in each direction to find the absolute closest
    for offset in 1..=5 {
        // Check slot + offset
        if let Some(time) = get_block_time(client, slot + offset)? {
            let diff = (time - target).abs();
            if diff < best_diff {
                best_diff = diff;
                best_slot = slot + offset;
            }
        }

        // Check slot - offset
        if slot >= offset {
            if let Some(time) = get_block_time(client, slot - offset)? {
                let diff = (time - target).abs();
                if diff < best_diff {
                    best_diff = diff;
                    best_slot = slot - offset;
                }
            }
        }
    }

    Ok(best_slot)
}

fn get_block_time(client: &RpcClient, slot: Slot) -> Result<Option<i64>> {
    match client.get_block_time(slot) {
        Ok(time) => Ok(Some(time)),
        Err(e) => {
            let err_str = e.to_string().to_lowercase();
            // Slot was skipped, block not available, or block pruned
            if err_str.contains("skipped")
                || err_str.contains("not available")
                || err_str.contains("not found")
                || err_str.contains("was cleaned up")
            {
                Ok(None)
            } else {
                Err(e).context(format!("Failed to get block time for slot {}", slot))
            }
        }
    }
}

fn get_slot_leader(client: &RpcClient, slot: Slot) -> Result<Option<String>> {
    // Try to get the block to find the leader from rewards
    let config = RpcBlockConfig {
        encoding: None,
        transaction_details: None,
        rewards: Some(true),
        commitment: Some(CommitmentConfig::finalized()),
        max_supported_transaction_version: Some(0),
    };

    match client.get_block_with_config(slot, config) {
        Ok(block) => Ok(block.rewards.and_then(|rewards| {
            rewards
                .iter()
                .find(|r| r.reward_type == Some(RewardType::Fee))
                .map(|r| r.pubkey.clone())
        })),
        Err(_) => {
            // Fall back to leader schedule
            match client.get_slot_leaders(slot, 1) {
                Ok(leaders) => Ok(leaders.first().map(|pk| pk.to_string())),
                Err(_) => Ok(None),
            }
        }
    }
}

fn format_timestamp(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn print_result(result: &BlockResult) {
    let delta_str = if result.delta_seconds == 0 {
        "exact match".to_string()
    } else if result.delta_seconds > 0 {
        format!("+{} seconds", result.delta_seconds)
    } else {
        format!("{} seconds", result.delta_seconds)
    };

    println!("\nBlock Found:");
    println!("  Slot:           {}", result.slot);
    println!("  Block Time:     {}", result.block_time_utc);
    println!("  Target Time:    {}", result.target_time_utc);
    println!("  Delta:          {}", delta_str);

    println!("\nLeader:");
    println!("  Identity:       {}", result.leader.as_deref().unwrap_or("unknown"));

    println!("\nEpoch Info:");
    println!("  Epoch:          {}", result.epoch);
    println!("  Slot in Epoch:  {} / {}", result.slot_in_epoch, result.slots_in_epoch);
    println!("  Progress:       {:.1}%", result.epoch_progress_percent);
    println!();
}
