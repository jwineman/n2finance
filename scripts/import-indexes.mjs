#!/usr/bin/env node
/**
 * Parses optional local historical index CSVs from `data/indexes/` (configured in
 * `data/indexes/manifest.json`) and imports them into local or remote Cloudflare KV
 * (`MARKET_CACHE`) using the exact `bars:<SYMBOL>` + `TickerMetadata` format expected
 * by `worker/src/cache.rs` (`CloudflareKvDataStore`).
 *
 * Usage:
 *   npm run import:indexes                    # Import into local Wrangler KV (default)
 *   npm run import:indexes -- --remote        # Import into remote production Cloudflare KV
 *   npm run import:indexes -- --dry-run       # Parse, validate, and show summary only
 *   npm run import:indexes -- --only IDX-KF-USSV
 */

import fs from 'node:fs';
import path from 'node:path';
import {
  formatBytes,
  readLocalCachedBars,
  requireFlagValue,
  runWranglerBulkPut,
} from './kv-utils.mjs';
import { isValidRealKvNamespaceId, resolveKvNamespaceId, ROOT_DIR } from './wrangler-env.mjs';

const INDEXES_DIR = path.join(ROOT_DIR, 'data', 'indexes');
const MANIFEST_PATH = path.join(INDEXES_DIR, 'manifest.json');

function parseArgs(argv) {
  const opts = {
    mode: 'local', // 'local' | 'remote'
    dryRun: false,
    preview: false,
    binding: 'MARKET_CACHE',
    namespaceId: null,
    only: null,
    help: false,
  };

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    switch (arg) {
      case '--local':
        opts.mode = 'local';
        break;
      case '--remote':
        opts.mode = 'remote';
        break;
      case '--dry-run':
        opts.dryRun = true;
        break;
      case '--preview':
        opts.preview = true;
        break;
      case '--binding':
        opts.binding = requireFlagValue(argv, ++i, '--binding');
        break;
      case '--namespace-id':
        opts.namespaceId = requireFlagValue(argv, ++i, '--namespace-id');
        break;
      case '--only':
        opts.only = requireFlagValue(argv, ++i, '--only').toUpperCase();
        break;
      case '-h':
      case '--help':
        opts.help = true;
        break;
      default:
        console.error(`Unknown argument: ${arg}`);
        process.exit(1);
    }
  }
  return opts;
}

function printHelp() {
  console.log(`Usage: node scripts/import-indexes.mjs [options]

Options:
  --local               Import into local Wrangler dev KV (default)
  --remote              Import into remote production Cloudflare KV
  --dry-run             Parse, validate, and print summary without writing to KV
  --only <SYMBOL>       Import only the matching manifest symbol (e.g. IDX-KF-USSV)
  --binding <name>      KV binding name in wrangler.jsonc (default: MARKET_CACHE)
  --namespace-id <id>   Explicit KV namespace ID (defaults to CLOUDFLARE_KV_NAMESPACE_ID)
  --preview             Target the preview namespace
  -h, --help            Show this help message`);
}

function normalizeDate(raw) {
  const trimmed = raw.trim();
  if (/^\d{4}-\d{2}-\d{2}$/.test(trimmed)) return trimmed;
  if (/^\d{8}$/.test(trimmed)) {
    return `${trimmed.slice(0, 4)}-${trimmed.slice(4, 6)}-${trimmed.slice(6, 8)}`;
  }
  const slash = /^(\d{1,2})\/(\d{1,2})\/(\d{4})$/.exec(trimmed);
  if (slash) {
    const mm = slash[1].padStart(2, '0');
    const dd = slash[2].padStart(2, '0');
    return `${slash[3]}-${mm}-${dd}`;
  }
  return null;
}

/**
 * Parses the first (Value-Weighted Daily) table of a Kenneth French Data Library CSV,
 * compounding daily percentage returns in `columnName` into a synthetic total-return price
 * index starting at 100.0.
 */
function parseKenFrenchDailyCsv(csvText, columnName, minDate) {
  const lines = csvText.split(/\r?\n/);
  let headerIdx = -1;
  let colIdx = -1;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line.includes(',')) continue;
    const cols = line.split(',').map((c) => c.trim());
    const matchIdx = cols.findIndex((c) => c.toLowerCase() === columnName.toLowerCase());
    if (matchIdx > 0) {
      headerIdx = i;
      colIdx = matchIdx;
      break;
    }
  }

  if (headerIdx === -1 || colIdx === -1) {
    throw new Error(`Column "${columnName}" not found in Ken French CSV.`);
  }

  const dailyReturns = [];
  for (let i = headerIdx + 1; i < lines.length; i++) {
    const rawLine = lines[i].trim();
    if (!rawLine) {
      // Blank line ends the first (Value Weighted Daily) table before Equal Weighted begins.
      if (dailyReturns.length > 0) break;
      continue;
    }
    const parts = rawLine.split(',');
    const dateStr = normalizeDate(parts[0] ?? '');
    if (!dateStr) {
      if (dailyReturns.length > 0) break;
      continue;
    }
    if (minDate && dateStr < minDate) continue;

    const pct = Number((parts[colIdx] ?? '').trim());
    // Ken French uses -99.99 or -999 to denote missing observations.
    if (!Number.isFinite(pct) || pct <= -99.0) continue;
    dailyReturns.push({ date: dateStr, ret: pct / 100.0 });
  }

  return compoundReturnsToBars(dailyReturns);
}

/**
 * Parses a generic CSV with a date column and either an index price level (`valueKind: "level"`)
 * or daily return (`"return_pct"` for percent like `0.45`, or `"return_decimal"` for `0.0045`).
 */
function parseGenericCsv(csvText, entry) {
  const lines = csvText.split(/\r?\n/).filter((l) => l.trim().length > 0);
  if (lines.length < 2) {
    throw new Error(`CSV "${entry.file}" has fewer than 2 rows.`);
  }

  const headers = lines[0].split(',').map((h) => h.trim().replace(/^"|"$/g, ''));
  const dateColName = entry.dateColumn ?? 'Date';
  const valColName = entry.valueColumn ?? 'Close';
  const adjColName = entry.adjCloseColumn ?? null;

  const dateIdx = headers.findIndex((h) => h.toLowerCase() === dateColName.toLowerCase());
  const valIdx = headers.findIndex((h) => h.toLowerCase() === valColName.toLowerCase());
  const adjIdx = adjColName
    ? headers.findIndex((h) => h.toLowerCase() === adjColName.toLowerCase())
    : -1;

  if (dateIdx === -1) throw new Error(`Date column "${dateColName}" not found in ${entry.file}`);
  if (valIdx === -1) throw new Error(`Value column "${valColName}" not found in ${entry.file}`);

  const valueKind = entry.valueKind ?? 'level';
  const rows = [];

  for (let i = 1; i < lines.length; i++) {
    const parts = lines[i].split(',').map((p) => p.trim().replace(/^"|"$/g, ''));
    const dateStr = normalizeDate(parts[dateIdx] ?? '');
    if (!dateStr) continue;
    if (entry.minDate && dateStr < entry.minDate) continue;

    const rawVal = Number((parts[valIdx] ?? '').replace(/%$/, ''));
    if (!Number.isFinite(rawVal)) continue;

    if (valueKind === 'level') {
      if (rawVal <= 0) continue;
      const rawAdj = adjIdx >= 0 ? Number(parts[adjIdx]) : rawVal;
      const adj = Number.isFinite(rawAdj) && rawAdj > 0 ? rawAdj : rawVal;
      rows.push({ date: dateStr, close: rawVal, adj_close: adj });
    } else {
      const ret = valueKind === 'return_pct' ? rawVal / 100.0 : rawVal;
      if (ret <= -0.99) continue;
      rows.push({ date: dateStr, ret });
    }
  }

  // Deduplicate and sort chronologically
  const byDate = new Map();
  for (const row of rows) {
    byDate.set(row.date, row);
  }
  const sorted = [...byDate.values()].sort((a, b) => (a.date < b.date ? -1 : 1));

  if (valueKind === 'level') {
    return sorted;
  }
  return compoundReturnsToBars(sorted);
}

function compoundReturnsToBars(dailyReturns) {
  const bars = [];
  let level = 100.0;
  for (const { date, ret } of dailyReturns) {
    level *= 1.0 + ret;
    if (!Number.isFinite(level) || level <= 0) continue;
    const rounded = Number(level.toFixed(6));
    bars.push({ date, close: rounded, adj_close: rounded });
  }
  return bars;
}

function computeOverlapCorrelation(indexBars, liveBars) {
  const idxMap = new Map(indexBars.map((b) => [b.date, b.adj_close]));
  const common = [];
  for (const b of liveBars) {
    const idxVal = idxMap.get(b.date);
    if (typeof idxVal === 'number' && idxVal > 0 && b.adj_close > 0) {
      common.push({ date: b.date, idx: idxVal, live: b.adj_close });
    }
  }
  if (common.length < 30) return null;

  const xs = [];
  const ys = [];
  for (let i = 1; i < common.length; i++) {
    xs.push(common[i].idx / common[i - 1].idx - 1);
    ys.push(common[i].live / common[i - 1].live - 1);
  }
  const n = xs.length;
  const meanX = xs.reduce((a, b) => a + b, 0) / n;
  const meanY = ys.reduce((a, b) => a + b, 0) / n;
  let cov = 0;
  let varX = 0;
  let varY = 0;
  for (let i = 0; i < n; i++) {
    const dx = xs[i] - meanX;
    const dy = ys[i] - meanY;
    cov += dx * dy;
    varX += dx * dx;
    varY += dy * dy;
  }
  const denom = Math.sqrt(varX * varY);
  if (denom <= 1e-12) return null;
  return {
    corr: cov / denom,
    days: common.length,
    from: common[0].date,
    to: common[common.length - 1].date,
  };
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  if (!fs.existsSync(MANIFEST_PATH)) {
    console.error(`Missing index manifest at ${MANIFEST_PATH}`);
    process.exit(1);
  }

  const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, 'utf8'));
  const entries = (manifest.indexes ?? []).filter(
    (entry) => !opts.only || entry.symbol.toUpperCase() === opts.only
  );

  if (entries.length === 0) {
    console.error(opts.only ? `No manifest entry found for "${opts.only}".` : 'Manifest is empty.');
    process.exit(1);
  }

  const syncedAt = Math.floor(Date.now() / 1000);
  const records = [];

  console.log(`\nParsing historical index CSVs from ${path.relative(ROOT_DIR, INDEXES_DIR)}:`);

  for (const entry of entries) {
    const csvPath = path.join(INDEXES_DIR, entry.file);
    if (!fs.existsSync(csvPath)) {
      const hint = entry.sourceUrl ?? entry.notes ?? 'drop CSV in data/indexes/ to enable';
      if (opts.only) {
        console.error(`Missing CSV file for ${entry.symbol}: ${csvPath}\n  Source: ${hint}`);
        process.exit(1);
      }
      console.log(`  [skip] ${entry.symbol.padEnd(14)} (${entry.file} not found — ${hint})`);
      continue;
    }

    const csvText = fs.readFileSync(csvPath, 'utf8');
    const bars =
      entry.format === 'ken_french_daily'
        ? parseKenFrenchDailyCsv(csvText, entry.column, entry.minDate)
        : parseGenericCsv(csvText, entry);

    if (bars.length < 2) {
      console.error(`Parsed fewer than 2 valid bars from ${entry.file} (${entry.symbol}).`);
      process.exit(1);
    }

    const value = JSON.stringify(bars);
    const metadata = {
      symbol: entry.symbol,
      name: entry.name ?? entry.symbol,
      currency: 'USD',
      first_date: bars[0].date,
      last_date: bars[bars.length - 1].date,
      row_count: bars.length,
      last_synced_at: syncedAt,
    };

    records.push({
      key: `bars:${entry.symbol}`,
      value,
      metadata,
    });

    console.log(
      `  ${entry.symbol.padEnd(14)} ${String(bars.length).padStart(6)} bars  ${metadata.first_date} -> ${metadata.last_date}  (${formatBytes(Buffer.byteLength(value, 'utf8')).padStart(9)})`
    );

    for (const etf of entry.linkedEtfs ?? []) {
      const liveBars = readLocalCachedBars(etf);
      if (liveBars) {
        const stats = computeOverlapCorrelation(bars, liveBars);
        if (stats) {
          console.log(
            `    ↳ overlap with cached ${etf}: r = ${stats.corr.toFixed(4)} over ${stats.days} trading days (${stats.from} -> ${stats.to})`
          );
        }
      }
    }
  }

  if (records.length === 0) {
    console.log('\nNo CSV files available to import.');
    return;
  }

  if (opts.dryRun) {
    console.log('\nDry run complete (no KV writes performed).');
    return;
  }

  const effectiveNamespaceId = resolveKvNamespaceId({
    explicitId: opts.namespaceId,
    binding: opts.binding,
  });

  if (opts.mode === 'remote' && !isValidRealKvNamespaceId(effectiveNamespaceId)) {
    console.error(
      `\nError: CLOUDFLARE_KV_NAMESPACE_ID is not set (and --namespace-id was not provided).\n` +
        `Create your Cloudflare KV namespace first:\n\n` +
        `  npx wrangler kv namespace create ${opts.binding}\n\n` +
        `Then set CLOUDFLARE_KV_NAMESPACE_ID in .env (see .env.example) or pass --namespace-id <id>.`
    );
    process.exit(1);
  }

  console.log(
    `\nImporting ${records.length} index series into ${opts.mode.toUpperCase()} Cloudflare KV...`
  );

  const { exitCode } = runWranglerBulkPut(records, {
    mode: opts.mode,
    binding: opts.binding,
    namespaceId: effectiveNamespaceId,
    preview: opts.preview,
    tmpPrefix: 'portfolio-index-import-',
  });

  if (exitCode !== 0) process.exit(exitCode);

  console.log(`\nImported ${records.length} index series into ${opts.mode} KV successfully.`);
}

main();
