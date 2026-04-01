# decode-governance-proposal

Decode executable instructions stored in SPL Governance proposal transaction accounts.

This tool accepts either:
- a proposal pubkey, or
- a Realms URL containing `/proposal/<PROPOSAL_PUBKEY>`

It then fetches proposal transaction accounts from the governance program, decodes SPL Governance `InstructionData`, and prints:
- instruction program id
- instruction accounts (`pubkey`, `is_signer`, `is_writable`)
- instruction data bytes

## Usage

```bash
decode-governance-proposal [OPTIONS] --rpc-url <RPC_URL> <PROPOSAL_OR_URL>
```

## Options

| Option | Description |
|--------|-------------|
| `-r, --rpc-url <URL>` | RPC endpoint (or set `RPC_URL` env var) |
| `--governance-program-id <PUBKEY>` | Governance program id (optional; defaults to proposal account owner) |
| `--json` | Output as JSON |
| `-h, --help` | Print help |

## Example

```bash
decode-governance-proposal \
  -r https://api.mainnet-beta.solana.com \
  "https://v2.realms.today/dao/jjCAwuuNpJCNMLAanpwgJZ6cdXzLPXe2GfD6TaDQBXt/proposal/GkNkHVhCyBzudNSnEz1c7LnETFt1qvEmh6UiUmuYdyiE"
```
