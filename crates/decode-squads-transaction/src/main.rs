use std::{fmt, str::FromStr, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use borsh::BorshDeserialize;
use clap::Parser;
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    commitment_config::{CommitmentConfig, CommitmentLevel},
    hash::hash,
    pubkey::Pubkey,
};

#[derive(Parser)]
#[command(name = "decode-squads-transaction")]
#[command(about = "Decode attached instruction payloads for a Squads v3 multisig transaction")]
#[command(version)]
struct Cli {
    /// Squads transaction address or URL containing /transactions/<TRANSACTION_PUBKEY>
    #[arg(value_name = "TRANSACTION_OR_URL")]
    transaction_or_url: String,

    /// RPC endpoint URL
    #[arg(short, long, env = "RPC_URL")]
    rpc_url: String,

    /// Squads program id (if omitted, derived from transaction account owner)
    #[arg(long)]
    squads_program_id: Option<Pubkey>,

    /// Output as JSON
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
enum MsTransactionStatus {
    Draft,
    Active,
    ExecuteReady,
    Executed,
    Rejected,
    Cancelled,
}

impl fmt::Display for MsTransactionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draft => write!(f, "Draft"),
            Self::Active => write!(f, "Active"),
            Self::ExecuteReady => write!(f, "ExecuteReady"),
            Self::Executed => write!(f, "Executed"),
            Self::Rejected => write!(f, "Rejected"),
            Self::Cancelled => write!(f, "Cancelled"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct MsTransactionBody {
    creator: Pubkey,
    ms: Pubkey,
    transaction_index: u32,
    authority_index: u32,
    authority_bump: u8,
    status: MsTransactionStatus,
    instruction_index: u8,
    bump: u8,
    approved: Vec<Pubkey>,
    rejected: Vec<Pubkey>,
    cancelled: Vec<Pubkey>,
    executed_index: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct MsAccountMeta {
    pubkey: Pubkey,
    is_signer: bool,
    is_writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct MsInstructionBody {
    program_id: Pubkey,
    keys: Vec<MsAccountMeta>,
    data: Vec<u8>,
    instruction_index: u8,
    bump: u8,
    executed: bool,
}

#[derive(serde::Serialize)]
struct Output {
    transaction: String,
    squads_program_id: String,
    squads_program_id_source: String,
    creator: String,
    multisig: String,
    transaction_index: u32,
    authority_index: u32,
    authority_bump: u8,
    transaction_status: String,
    instruction_count: u8,
    executed_index: u8,
    approved: Vec<String>,
    rejected: Vec<String>,
    cancelled: Vec<String>,
    instructions: Vec<DecodedInstructionAccount>,
}

#[derive(serde::Serialize)]
struct DecodedInstructionAccount {
    instruction_account: String,
    instruction_index: u8,
    pda_bump_stored: u8,
    pda_bump_derived: u8,
    executed: bool,
    program_id: String,
    accounts: Vec<DecodedAccountMeta>,
    data: Vec<u8>,
    data_hex: String,
}

#[derive(serde::Serialize)]
struct DecodedAccountMeta {
    pubkey: String,
    is_signer: bool,
    is_writable: bool,
}

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    let transaction = parse_transaction_input(&cli.transaction_or_url)?;
    let client = RpcClient::new_with_timeout_and_commitment(
        &cli.rpc_url,
        Duration::from_secs(30),
        CommitmentConfig { commitment: CommitmentLevel::Finalized },
    );

    let (squads_program_id, squads_program_id_source) =
        resolve_squads_program_id(&client, transaction, cli.squads_program_id)?;

    let transaction_account = client
        .get_account(&transaction)
        .with_context(|| format!("Failed to fetch transaction account {transaction}"))?;

    if transaction_account.owner != squads_program_id {
        bail!(
            "Transaction account owner {} does not match Squads program id {}",
            transaction_account.owner,
            squads_program_id
        );
    }

    let tx = decode_ms_transaction(&transaction_account.data)?;
    let instructions =
        decode_ms_instructions(&client, squads_program_id, transaction, tx.instruction_index)?;

    let output = Output {
        transaction: transaction.to_string(),
        squads_program_id: squads_program_id.to_string(),
        squads_program_id_source,
        creator: tx.creator.to_string(),
        multisig: tx.ms.to_string(),
        transaction_index: tx.transaction_index,
        authority_index: tx.authority_index,
        authority_bump: tx.authority_bump,
        transaction_status: tx.status.to_string(),
        instruction_count: tx.instruction_index,
        executed_index: tx.executed_index,
        approved: tx.approved.iter().map(ToString::to_string).collect(),
        rejected: tx.rejected.iter().map(ToString::to_string).collect(),
        cancelled: tx.cancelled.iter().map(ToString::to_string).collect(),
        instructions,
    };

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        print_output(&output);
    }

    Ok(())
}

fn parse_transaction_input(input: &str) -> Result<Pubkey> {
    let input = input.trim();

    if let Ok(pubkey) = Pubkey::from_str(input) {
        return Ok(pubkey);
    }

    for marker in ["/transactions/", "/transaction/", "/tx/"] {
        if let Some(idx) = input.find(marker) {
            let suffix = &input[(idx + marker.len())..];
            let candidate = suffix.split(['/', '?', '#']).next().unwrap_or_default();
            if let Ok(pubkey) = Pubkey::from_str(candidate) {
                return Ok(pubkey);
            }
        }
    }

    if let Some((_, after)) = input.split_once("transaction=") {
        let candidate = after.split(['&', '#']).next().unwrap_or_default();
        if let Ok(pubkey) = Pubkey::from_str(candidate) {
            return Ok(pubkey);
        }
    }

    bail!(
        "Unable to parse transaction pubkey from '{input}'. Pass a transaction address or URL containing /transactions/<PUBKEY>"
    );
}

fn resolve_squads_program_id(
    client: &RpcClient,
    transaction: Pubkey,
    provided: Option<Pubkey>,
) -> Result<(Pubkey, String)> {
    if let Some(program_id) = provided {
        return Ok((program_id, "provided by --squads-program-id".to_string()));
    }

    let transaction_account = client.get_account(&transaction).with_context(|| {
        format!("Failed to fetch transaction account {transaction} to derive Squads program id")
    })?;

    Ok((transaction_account.owner, "derived from transaction account owner".to_string()))
}

fn decode_ms_transaction(data: &[u8]) -> Result<MsTransactionBody> {
    let discriminator = anchor_account_discriminator("MsTransaction");
    if data.len() < 8 {
        bail!("MsTransaction account data too short");
    }

    if data[..8] != discriminator {
        bail!("Account discriminator does not match Squads MsTransaction");
    }

    deserialize_borsh_with_padding(&data[8..]).context("Invalid MsTransaction Borsh payload")
}

fn decode_ms_instructions(
    client: &RpcClient,
    squads_program_id: Pubkey,
    transaction: Pubkey,
    instruction_count: u8,
) -> Result<Vec<DecodedInstructionAccount>> {
    if instruction_count == 0 {
        return Ok(Vec::new());
    }

    let mut decoded = Vec::with_capacity(instruction_count as usize);

    for ix_index in 1..=instruction_count {
        let ix_seed = [ix_index];
        let (instruction_pda, derived_bump) = Pubkey::find_program_address(
            &[b"squad", transaction.as_ref(), &ix_seed, b"instruction"],
            &squads_program_id,
        );

        let ix_account = client
            .get_account(&instruction_pda)
            .with_context(|| format!("Failed to fetch instruction account {instruction_pda}"))?;

        if ix_account.owner != squads_program_id {
            bail!(
                "Instruction account {} owner {} does not match Squads program id {}",
                instruction_pda,
                ix_account.owner,
                squads_program_id
            );
        }

        let ms_ix = decode_ms_instruction(&ix_account.data).with_context(|| {
            format!(
                "Failed to decode MsInstruction {} (expected index {})",
                instruction_pda, ix_index
            )
        })?;

        if ms_ix.instruction_index != ix_index {
            return Err(anyhow!(
                "Instruction index mismatch for {}: decoded {}, expected {}",
                instruction_pda,
                ms_ix.instruction_index,
                ix_index
            ));
        }

        decoded.push(DecodedInstructionAccount {
            instruction_account: instruction_pda.to_string(),
            instruction_index: ms_ix.instruction_index,
            pda_bump_stored: ms_ix.bump,
            pda_bump_derived: derived_bump,
            executed: ms_ix.executed,
            program_id: ms_ix.program_id.to_string(),
            accounts: ms_ix
                .keys
                .iter()
                .map(|key| DecodedAccountMeta {
                    pubkey: key.pubkey.to_string(),
                    is_signer: key.is_signer,
                    is_writable: key.is_writable,
                })
                .collect(),
            data: ms_ix.data.clone(),
            data_hex: to_hex(&ms_ix.data),
        });
    }

    Ok(decoded)
}

fn decode_ms_instruction(data: &[u8]) -> Result<MsInstructionBody> {
    let discriminator = anchor_account_discriminator("MsInstruction");
    if data.len() < 8 {
        bail!("MsInstruction account data too short");
    }

    if data[..8] != discriminator {
        bail!("Account discriminator does not match Squads MsInstruction");
    }

    deserialize_borsh_with_padding(&data[8..]).context("Invalid MsInstruction Borsh payload")
}

fn anchor_account_discriminator(account_name: &str) -> [u8; 8] {
    let preimage = format!("account:{account_name}");
    let hash = hash(preimage.as_bytes());
    let mut out = [0u8; 8];
    out.copy_from_slice(&hash.to_bytes()[0..8]);
    out
}

fn deserialize_borsh_with_padding<T: BorshDeserialize>(data: &[u8]) -> Result<T> {
    let mut data_slice = data;
    T::deserialize(&mut data_slice).context("Borsh deserialization failed")
}

fn to_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn print_output(output: &Output) {
    println!("Transaction: {}", output.transaction);
    println!("Squads Program: {}", output.squads_program_id);
    println!("Squads Program Source: {}", output.squads_program_id_source);
    println!("Creator: {}", output.creator);
    println!("Multisig: {}", output.multisig);
    println!("Transaction Index: {}", output.transaction_index);
    println!("Authority Index: {}", output.authority_index);
    println!("Authority Bump: {}", output.authority_bump);
    println!("Status: {}", output.transaction_status);
    println!("Instruction Count: {}", output.instruction_count);
    println!("Executed Index: {}", output.executed_index);
    println!("Approved Count: {}", output.approved.len());
    println!("Rejected Count: {}", output.rejected.len());
    println!("Cancelled Count: {}", output.cancelled.len());

    for instruction in &output.instructions {
        println!();
        println!("Instruction Account: {}", instruction.instruction_account);
        println!("  Instruction Index: {}", instruction.instruction_index);
        println!("  PDA Bump Stored: {}", instruction.pda_bump_stored);
        println!("  PDA Bump Derived: {}", instruction.pda_bump_derived);
        println!("  Executed: {}", instruction.executed);
        println!("  Program: {}", instruction.program_id);
        if instruction.accounts.is_empty() {
            println!("  Accounts: []");
        } else {
            println!("  Accounts:");
            for (account_idx, account) in instruction.accounts.iter().enumerate() {
                println!(
                    "    [{account_idx}] {} signer={} writable={}",
                    account.pubkey, account.is_signer, account.is_writable
                );
            }
        }
        println!("  Data (bytes): {:?}", instruction.data);
        println!("  Data (hex): {}", instruction.data_hex);
    }
}
