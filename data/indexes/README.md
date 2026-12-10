# Historical Index CSVs (`data/indexes/`)

Version-controlled daily historical index datasets used to extend backtests prior to younger ETF inception dates.

## How it works

1. **CSVs live here** so a fresh environment can rebuild all historical index data without re-scraping upstream sources.
2. **Import into Cloudflare KV (`MARKET_CACHE`)** under store-only `bars:IDX-*` keys:
   ```bash
   npm run import:indexes                 # Import into local Wrangler KV (default)
   npm run import:indexes -- --remote     # Import into production Cloudflare KV
   npm run import:indexes -- --dry-run    # Parse & validate without writing to KV
   ```
3. **ETF ↔ Index connections** are declared manually in `core/src/market_data.rs` (`PriceSource::resolve`), right next to the full-proxy swaps (`GLDM -> GLD`, `IBIT -> BTC-USD`, `ETHB -> ETH-USD`).
4. When `MarketDataService` loads a linked ETF (e.g., `AVUV`, `AVDV`, `SPMO`, `DBMF`), it reads the `IDX-*` key from `DataStore` (never calling Yahoo Finance for `IDX-*`), splices pre-inception history onto the front of the live ETF bars with annual expense-ratio drag applied, and preserves the live ETF's `adj_close / close` dividend ratio seamlessly across the boundary.

## Included & configured series

| KV Symbol | File | Linked ETF | Source |
|---|---|---|---|
| `IDX-KF-USSV` | `6_Portfolios_2x3_Daily.csv` (`SMALL HiBM`) | `AVUV` | Kenneth French Data Library (public domain, daily 1926+) |
| `IDX-KF-INTLSV` | `Developed_ex_US_6_Portfolios_ME_BE-ME_Daily.csv` (`SMALL HiBM`) | `AVDV` | Kenneth French Data Library (public domain, daily 1990+) |
| `IDX-KF-USMOM` | `10_Portfolios_Prior_12_2_Daily.csv` (`Hi PRIOR`) | `SPMO` | Kenneth French Data Library (public domain, daily 1926+) |
| `IDX-SGCTA` *(optional)* | `sg-cta.csv` | `DBMF` | Drop daily SG CTA CSV here (BarclayHedge / SG Prime Services) |
| `IDX-MARNX` *(optional)* | `marnx.csv` | `CLSE` | Drop daily adjusted NAV CSV for MARNX (2009-12-29 → 2022-02-22) |

## Adding a new index connection

1. Drop the daily CSV into `data/indexes/`.
2. Register it in `data/indexes/manifest.json` (`ken_french_daily` or `generic_csv` with `valueKind: "level"` or `"return_pct"`).
3. Add the ETF → `IDX-*` mapping in `core/src/market_data.rs` (`PriceSource::resolve`).
4. Run `npm run import:indexes` (and `-- --remote` before deploying).
