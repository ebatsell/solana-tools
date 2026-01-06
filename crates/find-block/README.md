# find-block

Find the Solana block closest to a given timestamp.

## Usage

```bash
find-block [OPTIONS] --rpc-url <RPC_URL> <TIMESTAMP>
```

## Options

| Option | Description |
|--------|-------------|
| `-r, --rpc-url <URL>` | RPC endpoint (or set `RPC_URL` env var) |
| `--json` | Output as JSON |
| `-h, --help` | Print help |

## Timestamp Formats

| Format | Example |
|--------|---------|
| Unix timestamp | `1705329000` |
| ISO 8601 | `2024-01-15T14:30:00Z` |
| Date-time | `"2024-01-15 14:30:00"` |
| US format | `"Dec 19, 2025 2:20:12 AM"` |
| Relative | `"1 hour ago"`, `"2 days ago"` |

## Examples

```bash
# Find block from 1 hour ago
find-block -r https://api.mainnet-beta.solana.com "1 hour ago"

# Find block at specific date
find-block -r $RPC_URL "2025-12-19 02:20:12"

# Output as JSON
find-block -r $RPC_URL "Dec 19, 2025 2:20:12 AM" --json
```

## Output

```
Block Found:
  Slot:           387651523
  Block Time:     2025-12-19 02:20:12 UTC
  Target Time:    2025-12-19 02:20:12 UTC
  Delta:          exact match

Leader:
  Identity:       Vote111...xxx

Epoch Info:
  Epoch:          897
  Slot in Epoch:  147523 / 432000
  Progress:       34.1%
```

## Algorithm

Uses binary search with slot-time estimation for efficiency:

1. Get latest slot and timestamp to calibrate
2. Estimate target slot using ~2.5 slots/second
3. Binary search to refine (~30 RPC calls max)
4. Linear refinement for exact match
