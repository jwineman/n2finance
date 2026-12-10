# Portfolio Backtester Roadmap / Feature Backlog

## Planned Features (Not Yet Implemented)

### Inflation-Adjusted ("Real Dollars") Mode
- **Goal**: Allow users to toggle between **Nominal USD** and **Inflation-Adjusted (Real Dollars)** across the equity curve, KPI strip, metrics table, and drawdown chart so returns reflect real purchasing power rather than nominal dollar growth alone.
- **Core / Data Ideas**:
  - Deflate daily portfolio and benchmark value curves (and DCA cashflows/ending values) by cumulative CPI / inflation index (e.g., FRED `CPIAUCSL` interpolated daily, cached in `MARKET_CACHE` KV just like `^IRX`).
  - Recompute real CAGR / real XIRR, real max drawdown (catching stealth inflationary drawdowns where nominal balances look flat while purchasing power falls), and real final purchasing power.
- **UI**:
  - Chart/view toggle: `Nominal ($)` | `Real (Inflation-Adj.)` with an info tooltip explaining purchasing-power adjustment.
