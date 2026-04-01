# decode-squads-transaction

Decode attached instruction payloads for a Squads v3 multisig transaction.

This tool accepts either:
- a Squads transaction pubkey, or
- a Squads URL containing `/transactions/.../tx/<TRANSACTION_PUBKEY>`

It fetches the transaction account, derives all `MsInstruction` PDAs from its
instruction count, and prints:
- instruction program id
- instruction accounts (`pubkey`, `is_signer`, `is_writable`)
- instruction data bytes

## Usage

```bash
decode-squads-transaction [OPTIONS] --rpc-url <RPC_URL> <TRANSACTION_OR_URL>
```

## Options

| Option | Description |
|--------|-------------|
| `-r, --rpc-url <URL>` | RPC endpoint (or set `RPC_URL` env var) |
| `--squads-program-id <PUBKEY>` | Squads program id (optional; defaults to transaction account owner) |
| `--json` | Output as JSON |
| `-h, --help` | Print help |

## Example

```bash
decode-squads-transaction \
  -r https://api.mainnet-beta.solana.com \
  "https://v3.squads.so/transactions/NmY5bU1hQloxQ3hMNUFhZDF1MkdES1h2a1ltTjlOQXQzQkJXdmIyRHd6anQ=/tx/NC62sRQdAyjRWrDYRe1kd9DDn6LLWrTgnHUXETByjv5"
```
