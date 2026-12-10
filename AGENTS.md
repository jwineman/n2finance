# Project Agent Rules — Portfolio Backtester (`AntiGravityOS`)

## Rule Scope
- **Project-only coding style**: Any coding style opinions or preferences the user gives in this workspace must be saved **only to this project** (in this `AGENTS.md` file or `.agents/rules/*.md`). Do **not** write coding style preferences to global configuration (`~/.gemini/`) unless the user explicitly asks to make them global.

## Developer Context & Teaching Lens
- The user is a senior engineer returning to hands-on coding (background in Go) and is using this project in part to learn **idiomatic Rust**.
- Do not over-explain general programming fundamentals, but when introducing or refactoring a non-obvious Rust-specific idiom (ownership/borrowing, lifetimes, enums as state machines, `Result`/`Option` combinators, traits, zero-cost abstractions), briefly call out *why* it is written that way.
- Never take lazy AI shortcuts (`.unwrap()`, `.expect()` in production code, unnecessary `.clone()` to satisfy the borrow checker, or raw `String` errors when a typed enum is clearer).

## Workspace Architecture
- `core/` (`backtester-core`): Pure, I/O-free quant engine, Yahoo parser, and hexagonal market-data service (`PriceApi`, `DataStore`, `MarketDataService`); compiles to both native and `wasm32-unknown-unknown`. Keep all side effects (HTTP, KV, clocks) out of `core/`.
- `worker/`: Cloudflare Workers WASM adapter (`YahooFinanceApi` via Workers `Fetch` + `CloudflareKvDataStore` via `MARKET_CACHE` KV), used both in production and locally via `wrangler dev`.
- `frontend/`: React 19 + TypeScript + Vite 6 + Tailwind v4 SPA.

## Rust Style & Verification
- Follow the installed `.agents/skills/rust-best-practices/SKILL.md` skill when writing, reviewing, or refactoring Rust code.
- Prefer idiomatic, community-standard Rust (`rustfmt` defaults, borrowing `&str`/`&[T]` over owned parameters, making invalid states unrepresentable with enums/newtypes, explicit error propagation with `?`).
- Keep `core/` unit tests next to the implementation (`#[cfg(test)] mod tests`).

## React & TypeScript Style
- Follow the installed `.agents/skills/vercel-composition-patterns/SKILL.md` skill when designing or refactoring React components.
- Prefer functional components, strict TypeScript types (no `any`), composition over boolean-prop proliferation, and derived values during render instead of redundant `useEffect` state sync.

## Testing, Local Iteration & Deploy Workflow
- Follow the installed `.agents/skills/test-driven-development/SKILL.md` skill for new features and bug fixes: write a failing behavioral test first, watch it fail for the right reason, implement the minimal fix, then refactor.
- Write clear, requirement-focused unit tests whose names and assertions make it immediately obvious to a human modifying the code *what* requirement broke and *why*.
- Prefer testing real behavior at boundaries (pure `core/` functions and `MarketDataService` with in-memory `DataStore`/`PriceApi` doubles, rendered DOM + user interactions via React Testing Library for `frontend/`) rather than brittle mocks of internal details.
- **Fast local iteration**: After local edits, run **only the targeted unit tests** for the changed area (e.g., `cargo test --offline <test_filter>` and/or `npm run test:frontend -- <test_file>`), then rebuild/restart the local server (`npm run dev:cf`) so changes can be tried locally right away. Do **not** run the full test suite or linters on every local edit.
- **GitHub PR & CI/CD deploy workflow**: Never push feature work directly to `main` or deploy locally from `npm run deploy:cf` unless the user explicitly asks. For each feature or fix:
  1. Create a focused feature branch off `main`, commit changes with clear messages, and open a Pull Request against `main` via `/opt/homebrew/bin/gh pr create`.
  2. GitHub Actions (`.github/workflows/ci-deploy.yml`) runs the full gate on every PR (`cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, Worker `wasm32-unknown-unknown` check, `cargo test --locked`, `npm --prefix frontend test`, and `npm --prefix frontend run build`) and automatically deploys to Cloudflare Workers (`npm run deploy:cf`) when merged to `main`.
  3. Locally before opening or updating a PR, run only targeted tests for the changed area (plus `cargo fmt` when editing Rust); do **not** duplicate the full CI suite (`clippy`, WASM check, full `cargo test`, full frontend Vitest suite, `vite build`) locally — let GitHub Actions serve as the single full gate.
- **Security audit suite**: Never run the Cloudflare / security audit suite automatically—only run it with explicit user permission (it is slow and token-heavy). Proactively ask the user whether they want to run it before merging/deploying when recent changes warrant a security review (e.g., Worker endpoints, upstream fetch/cache logic, input/URL parsing, or headers), and don't add it to deploy checklists automatically.

## Coding Style Preferences
- **Prefer declarative code**: Express *what* the domain rules and data transformations are rather than imperative plumbing—favor tagged enums / discriminated unions over boolean flags with ignored sibling fields, explicit data-driven inputs over implicit hidden lookups, and pure derived expressions / iterator combinators over stateful mutation loops.
- **Prefer immutable value objects**: Treat domain data as immutable values keyed by their content rather than mutable entities wrapped in surrogate IDs, avoiding reference indirection and in-place mutation plumbing wherever possible.
- **Keep the architecture UML diagram up to date**: Whenever data structures, domain boundaries, or key data flows change, update the `architecture_uml.md` artifact and explicitly summarize what was **added**, **changed**, or **removed** in the diagram.
