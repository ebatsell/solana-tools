use std::{fmt, str::FromStr, time::Duration};

use anyhow::{bail, Context, Result};
use borsh::BorshDeserialize;
use clap::Parser;
use solana_account_decoder_client_types::UiAccountEncoding;
use solana_client::{
    rpc_client::RpcClient,
    rpc_config::{RpcAccountInfoConfig, RpcProgramAccountsConfig},
    rpc_filter::{Memcmp, RpcFilterType},
};
use solana_sdk::{
    commitment_config::{CommitmentConfig, CommitmentLevel},
    pubkey::Pubkey,
};

const PROPOSAL_INSTRUCTION_V1_ACCOUNT_TYPE: u8 = 8;
const PROPOSAL_TRANSACTION_V2_ACCOUNT_TYPE: u8 = 13;

#[derive(Parser)]
#[command(name = "decode-governance-proposal")]
#[command(
    about = "Decode executable instructions stored in SPL Governance proposal transaction accounts"
)]
#[command(version)]
struct Cli {
    /// Proposal address or Realms URL containing /proposal/<PROPOSAL_PUBKEY>
    #[arg(value_name = "PROPOSAL_OR_URL")]
    proposal_or_url: String,

    /// RPC endpoint URL
    #[arg(short, long, env = "RPC_URL")]
    rpc_url: String,

    /// Governance program id (if omitted, derived from proposal account owner)
    #[arg(long)]
    governance_program_id: Option<Pubkey>,

    /// Output as JSON
    #[arg(long, default_value_t = false)]
    json: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct InstructionData {
    pub program_id: Pubkey,
    pub accounts: Vec<AccountMetaData>,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct AccountMetaData {
    pub pubkey: Pubkey,
    pub is_signer: bool,
    pub is_writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
enum TransactionExecutionStatus {
    None,
    Success,
    Error,
}

impl fmt::Display for TransactionExecutionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::Success => write!(f, "Success"),
            Self::Error => write!(f, "Error"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct ProposalInstructionV1Body {
    pub proposal: Pubkey,
    pub instruction_index: u16,
    pub hold_up_time: u32,
    pub instruction: InstructionData,
    pub executed_at: Option<i64>,
    pub execution_status: TransactionExecutionStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshDeserialize)]
struct ProposalTransactionV2Body {
    pub proposal: Pubkey,
    pub option_index: u8,
    pub transaction_index: u16,
    pub hold_up_time: u32,
    pub instructions: Vec<InstructionData>,
    pub executed_at: Option<i64>,
    pub execution_status: TransactionExecutionStatus,
    pub reserved_v2: [u8; 8],
}

#[derive(serde::Serialize)]
struct DecodedInstruction {
    index: usize,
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

#[derive(serde::Serialize)]
struct DecodedProposalTransaction {
    proposal_transaction_account: String,
    account_type: String,
    option_index: u8,
    transaction_index: u16,
    hold_up_time: u32,
    executed_at: Option<i64>,
    execution_status: String,
    instructions: Vec<DecodedInstruction>,
}

#[derive(serde::Serialize)]
struct Output {
    proposal: String,
    governance_program_id: String,
    governance_program_id_source: String,
    proposal_transactions: Vec<DecodedProposalTransaction>,
}

fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    let proposal = parse_proposal_input(&cli.proposal_or_url)?;
    let client = RpcClient::new_with_timeout_and_commitment(
        &cli.rpc_url,
        Duration::from_secs(30),
        CommitmentConfig { commitment: CommitmentLevel::Finalized },
    );

    let (governance_program_id, governance_program_id_source) =
        resolve_governance_program_id(&client, proposal, cli.governance_program_id)?;

    let decoded = decode_proposal_transactions(&client, proposal, governance_program_id)?;

    let output = Output {
        proposal: proposal.to_string(),
        governance_program_id: governance_program_id.to_string(),
        governance_program_id_source,
        proposal_transactions: decoded,
    };

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        print_output(&output);
    }

    Ok(())
}

fn parse_proposal_input(input: &str) -> Result<Pubkey> {
    let input = input.trim();

    if let Ok(pubkey) = Pubkey::from_str(input) {
        return Ok(pubkey);
    }

    if let Some(idx) = input.find("/proposal/") {
        let suffix = &input[(idx + "/proposal/".len())..];
        let candidate = suffix.split(['/', '?', '#']).next().unwrap_or_default();
        if let Ok(pubkey) = Pubkey::from_str(candidate) {
            return Ok(pubkey);
        }
    }

    bail!(
        "Unable to parse proposal pubkey from '{input}'. Pass a proposal address or a Realms URL containing /proposal/<PUBKEY>"
    );
}

fn resolve_governance_program_id(
    client: &RpcClient,
    proposal: Pubkey,
    provided: Option<Pubkey>,
) -> Result<(Pubkey, String)> {
    let proposal_account = client.get_account(&proposal).with_context(|| {
        format!("Failed to fetch proposal account {proposal} to derive governance program id")
    })?;

    if let Some(program_id) = provided {
        if proposal_account.owner != program_id {
            bail!(
                "Provided governance program id {} does not match proposal account owner {}",
                program_id,
                proposal_account.owner
            );
        }
        return Ok((
            program_id,
            "provided by --governance-program-id (validated against proposal account owner)"
                .to_string(),
        ));
    }

    Ok((proposal_account.owner, "derived from proposal account owner".to_string()))
}

fn decode_proposal_transactions(
    client: &RpcClient,
    proposal: Pubkey,
    governance_program_id: Pubkey,
) -> Result<Vec<DecodedProposalTransaction>> {
    // In SPL Governance v3.1, ProposalInstruction/ProposalTransaction accounts store
    // the `proposal` pubkey directly after the first byte account type discriminator.
    let proposal_filter =
        RpcFilterType::Memcmp(Memcmp::new_raw_bytes(1, proposal.to_bytes().into()));
    let config = RpcProgramAccountsConfig {
        filters: Some(vec![proposal_filter]),
        account_config: RpcAccountInfoConfig {
            encoding: Some(UiAccountEncoding::Base64),
            commitment: Some(CommitmentConfig { commitment: CommitmentLevel::Finalized }),
            ..RpcAccountInfoConfig::default()
        },
        ..RpcProgramAccountsConfig::default()
    };

    let accounts = client
        .get_program_accounts_with_config(&governance_program_id, config)
        .with_context(|| {
            format!(
                "Failed to fetch program accounts for governance program {}",
                governance_program_id
            )
        })?;

    let mut decoded = Vec::new();

    for (account_pubkey, account) in accounts {
        let Some(account_type) = account.data.first().copied() else {
            continue;
        };

        match account_type {
            PROPOSAL_INSTRUCTION_V1_ACCOUNT_TYPE => {
                let tx = decode_v1_account(&account.data, account_pubkey).with_context(|| {
                    format!("Failed to decode ProposalInstructionV1 account {}", account_pubkey)
                })?;
                decoded.push(tx);
            }
            PROPOSAL_TRANSACTION_V2_ACCOUNT_TYPE => {
                let tx = decode_v2_account(&account.data, account_pubkey).with_context(|| {
                    format!("Failed to decode ProposalTransactionV2 account {}", account_pubkey)
                })?;
                decoded.push(tx);
            }
            _ => {
                continue;
            }
        }
    }

    decoded.sort_by(|a, b| {
        a.option_index
            .cmp(&b.option_index)
            .then(a.transaction_index.cmp(&b.transaction_index))
            .then(a.proposal_transaction_account.cmp(&b.proposal_transaction_account))
    });

    Ok(decoded)
}

fn decode_v1_account(
    data: &[u8],
    proposal_transaction_account: Pubkey,
) -> Result<DecodedProposalTransaction> {
    if data.len() < 2 {
        bail!("Account data too short");
    }

    let body: ProposalInstructionV1Body = deserialize_borsh_with_padding(&data[1..])
        .context("Invalid ProposalInstructionV1 Borsh data")?;

    let instructions = vec![to_decoded_instruction(0, &body.instruction)];

    Ok(DecodedProposalTransaction {
        proposal_transaction_account: proposal_transaction_account.to_string(),
        account_type: "ProposalInstructionV1".to_string(),
        option_index: 0,
        transaction_index: body.instruction_index,
        hold_up_time: body.hold_up_time,
        executed_at: body.executed_at,
        execution_status: body.execution_status.to_string(),
        instructions,
    })
}

fn decode_v2_account(
    data: &[u8],
    proposal_transaction_account: Pubkey,
) -> Result<DecodedProposalTransaction> {
    if data.len() < 2 {
        bail!("Account data too short");
    }

    let body: ProposalTransactionV2Body = deserialize_borsh_with_padding(&data[1..])
        .context("Invalid ProposalTransactionV2 Borsh data")?;

    let instructions = body
        .instructions
        .iter()
        .enumerate()
        .map(|(ix_idx, ix)| to_decoded_instruction(ix_idx, ix))
        .collect();

    Ok(DecodedProposalTransaction {
        proposal_transaction_account: proposal_transaction_account.to_string(),
        account_type: "ProposalTransactionV2".to_string(),
        option_index: body.option_index,
        transaction_index: body.transaction_index,
        hold_up_time: body.hold_up_time,
        executed_at: body.executed_at,
        execution_status: body.execution_status.to_string(),
        instructions,
    })
}

fn to_decoded_instruction(index: usize, instruction: &InstructionData) -> DecodedInstruction {
    let accounts = instruction
        .accounts
        .iter()
        .map(|account| DecodedAccountMeta {
            pubkey: account.pubkey.to_string(),
            is_signer: account.is_signer,
            is_writable: account.is_writable,
        })
        .collect();

    DecodedInstruction {
        index,
        program_id: instruction.program_id.to_string(),
        accounts,
        data: instruction.data.clone(),
        data_hex: to_hex(&instruction.data),
    }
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
    println!("Proposal: {}", output.proposal);
    println!("Governance Program: {}", output.governance_program_id);
    println!("Governance Program Source: {}", output.governance_program_id_source);
    println!("Found {} proposal transaction account(s)", output.proposal_transactions.len());

    for tx in &output.proposal_transactions {
        println!();
        println!("Proposal Transaction Account: {}", tx.proposal_transaction_account);
        println!("  Account Type: {}", tx.account_type);
        println!("  Option Index: {}", tx.option_index);
        println!("  Transaction Index: {}", tx.transaction_index);
        println!("  Hold Up Time (seconds): {}", tx.hold_up_time);
        println!(
            "  Executed At (unix timestamp): {}",
            tx.executed_at.map(|v| v.to_string()).unwrap_or_else(|| "none".to_string())
        );
        println!("  Execution Status: {}", tx.execution_status);
        println!("  Instruction Count: {}", tx.instructions.len());

        for ix in &tx.instructions {
            println!("  Instruction #{}", ix.index);
            println!("    Program: {}", ix.program_id);
            if ix.accounts.is_empty() {
                println!("    Accounts: []");
            } else {
                println!("    Accounts:");
                for (account_idx, account) in ix.accounts.iter().enumerate() {
                    println!(
                        "      [{account_idx}] {} signer={} writable={}",
                        account.pubkey, account.is_signer, account.is_writable
                    );
                }
            }
            println!("    Data (bytes): {:?}", ix.data);
            println!("    Data (hex): {}", ix.data_hex);
        }
    }
}
