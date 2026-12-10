# Portfolio Backtester

Full-stack portfolio & trend-following backtesting web application written in **Rust** and **React (Vite + TypeScript + Tailwind + Recharts)**, structured to run either **locally (Axum + SQLite)** or on **Cloudflare Workers (Rust WebAssembly + KV + Workers Static Assets)**.

## Architecture

- **`core/` (`backtester-core`)**: Pure, platform-agnostic Rust quant engine (`models`, `backtest`, `trend`, `yahoo_parse`) shared by both the local server and Cloudflare Worker.
- **`worker/` (`portfolio-backtester-worker`)**: Cloudflare Worker (`workers-rs` → `wasm32-unknown-unknown`) serving `/api/*` with a **Cloudflare KV** (`MARKET_CACHE`) ticker cache and native Workers `Fetch`.
- **`backend/` (`portfolio-backtester-backend`)**: Local Axum HTTP server backed by SQLite (`backend/data/market_cache.db`).
- **`frontend/`**: React + TypeScript + Vite SPA (served by Vite in local dev or by Cloudflare Workers Static Assets in `wrangler.jsonc`).

## Features

- **Static Allocation & ±3% Drift Rebalancing:** Combine any ETFs/stocks summing to 100% (includes **Razor Sharpe** and `60/30/10 VT/GLDM/IBIT` presets).
- **Prometheus Basic Trend Program:** Two-speed binary trend (`21d` / `126d`), rolling inverse-volatility risk parity (`63d`), and breadth-scaled volatility targeting (`15%` max) with dynamic leverage, live signal snapshot, exposure chart, and 30-day signal heatmap.
- **Crypto Spot Proxies:** `IBIT` automatically uses `BTC-USD` (since `2014-09-17`) and `ETHB` uses `ETH-USD` (since `2017-11-09`) for deeper historical backtests.
- **Benchmarks:** Compares **CAGR**, **Annualized Volatility**, **Max Drawdown**, and **Sharpe Ratio** against **VT**, **SPY**, **QQQ**, **AOR (60/40)**, and (in trend mode) unfiltered **Static Beta**.

---

## Running with Cloudflare Workers Locally (No Deploy)

```bash
# Build React UI + run Rust WASM Worker + local KV via workerd
npm run dev:cf
```

Wrangler serves both the React UI and `/api/*` endpoints from `http://127.0.0.1:8787`.

### Deploying to Cloudflare (When Ready)

1. Create the KV namespace on your Cloudflare account:
   ```bash
   npx wrangler kv namespace create MARKET_CACHE
   ```
2. Replace the placeholder `id` in `wrangler.jsonc` with the returned namespace ID.
3. Deploy:
   ```bash
   npm run deploy:cf
   ```

---

## Running Locally (Axum + SQLite)

```bash
# Terminal 1: Rust API (port 8080)
cargo run --release -p portfolio-backtester-backend

# Terminal 2: React Dev Server (port 5173)
npm --prefix frontend run dev
```
