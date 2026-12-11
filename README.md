# n2finance — Portfolio Backtester

Full-stack portfolio & composable strategy backtesting web application written in **Rust (WebAssembly)** and **React 19 (TypeScript + Vite 6 + Tailwind v4 + Recharts)**, running **100% on Cloudflare Workers (WASM + KV + Workers Static Assets)** both locally (`wrangler dev`) and in production.

## Architecture

- **`core/` (`backtester-core`)**: Pure, I/O-free Rust quant engine (`portfolio`, `strategy`, `backtest`, `tax`, `fees`, `market_data`, `yahoo_parse`, `benchmarks`, `share`, `og_chart`, `models`, `error`). Compiles to both native targets (for fast tests) and `wasm32-unknown-unknown`. All side effects (HTTP, KV, clocks) live outside `core/`.
- **`worker/` (`portfolio-backtester-worker`)**: Cloudflare Workers WASM adapter (`workers-rs`) serving `/api/health`, `/api/backtest`, server-side Open Graph metadata/PNG chart thumbnails (`/api/og-chart.png`), and SPA routes (`/`, `/backtest`, `/backtest/chart`, `/backtest/data`, `/portfolios`, `/strategies`) backed by **Cloudflare KV** (`MARKET_CACHE`), a bounded in-isolate backtest response cache, and native Workers `Fetch`.
- **`frontend/`**: React 19 + TypeScript + Vite 6 + Tailwind v4 SPA served via Cloudflare Workers Static Assets (`wrangler.jsonc`).
- **`data/indexes/` & `scripts/`**: Optional pre-inception historical index manifest (`data/indexes/manifest.json`) and KV import scripts (`scripts/import-indexes.mjs`) for extending ETF backtests prior to fund inception when you provide local CSVs.

## Key Features

- **Composable Recursive Portfolios & Phase-Ordered Strategies**: Nest portfolios inside portfolios and attach deterministic strategies that execute in canonical phase order:
  1. **DCA (Contributions & Withdrawals)**, **Dividend Reinvestment (Water-Fill / DRIP)**, & **Annual Tax Drag** (April 15 prior-year ST/LT/dividend tax settlement with IRS-style loss carryforwards) — plus dual Time-Weighted (TWR) and Money-Weighted (XIRR / Dollar Wealth) analytics.
  2. **Risk Parity** — rolling inverse-volatility (`1/σ`) dynamic asset weighting.
  3. **Trend Following** — moving-average crossover regime filter routing risk-off exposure to cash or a defensive ETF.
  4. **Volatility Targeting & Leverage** — rolling realized-volatility scaling (fixed or breadth-scaled) and composable Fixed Ratio, Fixed Debt, or Max Leverage overlays with daily margin interest accrual.
  5. **Drift Band & Time-Based Rebalancing** — threshold or calendar/interval rebalancing.
- **Interactive Analytics (`/backtest/chart` & `/backtest/data`)**:
  - Growth of $10,000 equity curve with synchronized collapsible **Exposure & Allocation** (Gross Exposure & Leverage + Portfolio Weights Over Time) and **Drawdown** charts.
  - Multi-select pinned rebalance events and color-coded Buy / Sell / Ticker / Trend (Full / Half / Zero) pins on the chart.
  - **FIFO & HIFO tax-lot estimation** (short-term vs. long-term capital gains) computed as a pure post-pass over netted trades.
  - Historical 3-month T-Bill (`^IRX`) risk-free rate, daily dividend yield extraction from `adj_close / close`, and comparison against built-in benchmarks (**VT**, **AOR 60/40**, **SPY**, **QQQ**).
- **Declarative Proxies & Pre-Inception Index Stitching**: Automatically maps `GLDM → GLD`, `IBIT → BTC-USD`, and `ETHB → ETH-USD`, and stitches pre-inception KV index series (`AVUV`, `AVDV`, `SPMO`, `DBMF`, `CLSE`) with expense-ratio drag and continuous dividend ratios.
- **Shareable Links & Open Graph Thumbnails**: Encodes enabled series, custom portfolios/strategies, date range, scale, and selected backtest into a compact raw-deflated Base64url `?d=` URL parameter, with server-side 800×420 PNG previews at `/api/og-chart.png`.

---

## Local Development

Everything runs locally on Cloudflare's `workerd` runtime (with local KV persistence under `.wrangler/`):

```bash
# Install dependencies (Node >= 22.18.0, npm >= 11.10.0)
npm ci
npm --prefix frontend ci

# Optional: import local pre-inception historical index CSVs into KV, or seed remote KV from local Wrangler state
npm run import:indexes
npm run seed:cf -- --dry-run

# Build React UI + compile Rust WASM Worker + start local server
npm run dev:cf
```

Wrangler serves both the React SPA and `/api/*` endpoints at `http://localhost:8787`. Local development works out of the box without any Cloudflare account or env vars (using a local placeholder KV namespace); copy `.env.example` to `.env` and set `CLOUDFLARE_KV_NAMESPACE_ID` when connecting to your own Cloudflare KV namespace.

---

## Testing & Verification

```bash
# Rust formatting, Clippy lints, WASM compilation check, and unit + integration tests
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo check --locked -p portfolio-backtester-worker --target wasm32-unknown-unknown
cargo test --locked

# Frontend tests (Vitest + React Testing Library) and production build
npm run test:frontend
npm run build:frontend
```

---

## CI/CD & Production Deployment

Production deployments are automated via GitHub Actions ([`.github/workflows/ci-deploy.yml`](.github/workflows/ci-deploy.yml)):

- **On every Pull Request to `main`**: Runs `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, Worker `wasm32-unknown-unknown` check, `cargo test --locked`, `npm --prefix frontend test`, and `npm --prefix frontend run build`.
- **On merge to `main`**: Runs all checks above, then builds and deploys the Rust WASM Worker and frontend static assets to Cloudflare Workers (`npm run deploy:cf`) using Actions secrets `CLOUDFLARE_API_TOKEN` & `CLOUDFLARE_ACCOUNT_ID` and variable/secret `CLOUDFLARE_KV_NAMESPACE_ID` (created via `npx wrangler kv namespace create MARKET_CACHE`).
