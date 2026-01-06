# Solana Tools

A collection of CLI utilities for Solana blockchain operations.

## Tools

| Tool | Description |
|------|-------------|
| [find-block](crates/find-block/) | Find the block closest to a given timestamp |

## Installation

```bash
# Clone and build all tools
cargo build --release

# Binaries are in ./target/release/
```

## Configuration

Create a `.env` file (see `.env.example`):

```bash
RPC_URL=https://api.mainnet-beta.solana.com
```

Or pass `--rpc-url` / `-r` to each tool.

## License

MIT
