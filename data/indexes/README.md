# Historical Index CSVs (`data/indexes/`)

Optional local directory for daily historical index datasets used to extend backtests prior to younger ETF inception dates.

> **Note:** Raw `.csv` files are intentionally gitignored (`data/indexes/*.csv`) and not redistributed in this repository. All index backfills are completely optional — when an `IDX-*` key is absent from KV, the backtester seamlessly uses the live ETF history from Yahoo Finance.

## How it works

1. **Download any CSVs you want locally** into `data/indexes/` (see sources below).
2. **Import into Cloudflare KV (`MARKET_CACHE`)** under store-only `bars:IDX-*` keys:
   ```bash
   npm run import:indexes                 # Import into local Wrangler KV (default)
   npm run import:indexes -- --remote     # Import into remote production Cloudflare KV
   npm run import:indexes -- --dry-run    # Parse & validate without writing to KV
   ```
   Missing CSVs are skipped cleanly with a download hint. When targeting `--remote`, set `CLOUDFLARE_KV_NAMESPACE_ID` in `.env` (or pass `--namespace-id <id>`).
3. **ETF ↔ Index connections** are declared in `core/src/market_data.rs` (`PriceSource::resolve`), right next to the full-proxy swaps (`GLDM -> GLD`, `IBIT -> BTC-USD`, `ETHB -> ETH-USD`).
4. When `MarketData` loads a linked ETF (e.g., `AVUV`, `AVDV`, `SPMO`, `DBMF`, `CLSE`), it checks `DataStore` for the `IDX-*` key (never calling Yahoo Finance for `IDX-*`), splices pre-inception history onto the front of the live ETF bars with annual expense-ratio drag applied, and falls back to live ETF bars alone if the index is not present.

## Supported series (`manifest.json`)

| KV Symbol | Local File | Linked ETF | Source |
|---|---|---|---|
| `IDX-KF-USSV` | `6_Portfolios_2x3_Daily.csv` (`SMALL HiBM`) | `AVUV` | [Kenneth French Data Library](https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/ftp/6_Portfolios_2x3_daily_CSV.zip) (daily 1926+) |
| `IDX-KF-INTLSV` | `Developed_ex_US_6_Portfolios_ME_BE-ME_Daily.csv` (`SMALL HiBM`) | `AVDV` | [Kenneth French Data Library](https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/ftp/Developed_ex_US_6_Portfolios_ME_BE-ME_Daily_CSV.zip) (daily 1990+) |
| `IDX-KF-USMOM` | `10_Portfolios_Prior_12_2_Daily.csv` (`Hi PRIOR`) | `SPMO` | [Kenneth French Data Library](https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/ftp/10_Portfolios_Prior_12_2_Daily_CSV.zip) (daily 1926+) |
| `IDX-SGCTA` | `sg-cta.csv` | `DBMF` | Daily SG CTA Index CSV (`Date,Close` or daily `%` returns) |
| `IDX-MARNX` | `marnx.csv` | `CLSE` | Daily adjusted NAV CSV for MARNX (`2009-12-29` → `2022-02-22`) |

## Adding a new index connection

1. Drop the daily CSV into `data/indexes/`.
2. Register it in `data/indexes/manifest.json` (`ken_french_daily` or `generic_csv` with `valueKind: "level"` or `"return_pct"`).
3. Add the ETF → `IDX-*` mapping in `core/src/market_data.rs` (`PriceSource::resolve`).
4. Run `npm run import:indexes` (and `-- --remote` to push to production KV).
