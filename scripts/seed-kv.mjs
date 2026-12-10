#!/usr/bin/env node
/**
 * Seeds remote (or local) Cloudflare KV (`MARKET_CACHE`) with all cached daily
 * price series stored in local Wrangler KV state (`.wrangler/state/v3/kv`).
 *
 * Output matches `worker/src/cache.rs` (`CloudflareKvDataStore`) exactly:
 *   - key:      `bars:<SYMBOL>`
 *   - value:    JSON array of `{ date, close, adj_close }`
 *   - metadata: `{ symbol, name, currency, first_date, last_date, row_count, last_synced_at }`
 *
 * Usage:
 *   npm run seed:cf                       # Upload local KV entries to remote Cloudflare KV
 *   npm run seed:cf -- --dry-run          # Inspect local KV payload without uploading
 *   npm run seed:cf -- --local            # Upload to local `wrangler dev` KV
 *   npm run seed:cf -- --namespace-id ID  # Explicit Cloudflare KV namespace ID
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT_DIR = path.resolve(__dirname, '..');

const DEFAULT_WRANGLER_KV_DIR = path.join(ROOT_DIR, '.wrangler', 'state', 'v3', 'kv');
const WRANGLER_CONFIG_PATH = path.join(ROOT_DIR, 'wrangler.jsonc');
const PLACEHOLDER_NS_ID = '00000000000000000000000000000000';
const MAX_BATCH_BYTES = 25 * 1024 * 1024; // Conservative 25 MB per bulk put call

function requireFlagValue(argv, idx, flag) {
  const val = argv[idx];
  if (!val || val.startsWith('-')) {
    console.error(`Missing value for ${flag}`);
    process.exit(1);
  }
  return val;
}

function parseArgs(argv) {
  const opts = {
    mode: 'remote', // 'remote' | 'local'
    dryRun: false,
    preview: false,
    binding: 'MARKET_CACHE',
    namespaceId: null,
    outPath: null,
    help: false,
  };

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    switch (arg) {
      case '--remote':
        opts.mode = 'remote';
        break;
      case '--local':
        opts.mode = 'local';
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
      case '--out':
        opts.outPath = path.resolve(process.cwd(), requireFlagValue(argv, ++i, '--out'));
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
  console.log(`Usage: node scripts/seed-kv.mjs [options]

Options:
  --remote              Upload local Wrangler KV entries to remote Cloudflare KV (default)
  --local               Upload to local Wrangler dev KV (.wrangler/state/v3/kv)
  --dry-run             Export and print summary without calling wrangler
  --binding <name>      KV binding name in wrangler.jsonc (default: MARKET_CACHE)
  --namespace-id <id>   Explicit KV namespace ID (overrides --binding)
  --preview             Target the preview namespace
  --out <file>          Write the generated bulk JSON payload to a file
  -h, --help            Show this help message`);
}

function findBlobFile(kvRootDir, blobId) {
  // Miniflare blob IDs are single-segment hex strings; reject any traversal or separators.
  if (typeof blobId !== 'string' || !/^[a-f0-9]+$/i.test(blobId)) {
    return null;
  }
  const subdirs = fs.readdirSync(kvRootDir, { withFileTypes: true });
  for (const dirent of subdirs) {
    if (!dirent.isDirectory() || dirent.name === 'miniflare-KVNamespaceObject') continue;
    const blobsDir = path.join(kvRootDir, dirent.name, 'blobs');
    const candidate = path.join(blobsDir, blobId);
    if (!fs.existsSync(candidate)) continue;
    const stat = fs.lstatSync(candidate);
    if (!stat.isFile() || stat.isSymbolicLink()) continue;
    const realBlobs = fs.realpathSync(blobsDir);
    const realCandidate = fs.realpathSync(candidate);
    if (realCandidate.startsWith(realBlobs + path.sep)) {
      return realCandidate;
    }
  }
  return null;
}

function readFromLocalWranglerKv(kvRootDir) {
  const entries = new Map();
  const nsObjDir = path.join(kvRootDir, 'miniflare-KVNamespaceObject');
  if (!fs.existsSync(nsObjDir)) {
    return entries;
  }

  const sqliteFiles = fs
    .readdirSync(nsObjDir)
    .filter((f) => f.endsWith('.sqlite') && f !== 'metadata.sqlite');

  for (const file of sqliteFiles) {
    const db = new DatabaseSync(path.join(nsObjDir, file), { readOnly: true });
    try {
      const hasTable = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='_mf_entries'")
        .get();
      if (!hasTable) continue;

      const rows = db
        .prepare("SELECT key, blob_id, metadata FROM _mf_entries WHERE key LIKE 'bars:%'")
        .all();

      for (const row of rows) {
        if (!row.metadata) continue;
        const blobPath = findBlobFile(kvRootDir, row.blob_id);
        if (!blobPath) continue;

        let metadata;
        try {
          metadata = JSON.parse(String(row.metadata));
        } catch {
          continue;
        }
        if (!metadata?.symbol) continue;

        const value = fs.readFileSync(blobPath, 'utf8');
        if (!value || value === '[]') continue;

        const nextEntry = {
          key: String(row.key),
          value,
          metadata: {
            symbol: String(metadata.symbol),
            name: metadata.name ?? null,
            currency: metadata.currency ?? null,
            first_date: metadata.first_date ?? null,
            last_date: metadata.last_date ?? null,
            row_count: Number(metadata.row_count) || 0,
            last_synced_at: Number(metadata.last_synced_at) || Math.floor(Date.now() / 1000),
          },
          source: 'wrangler-local-kv',
        };

        const prev = entries.get(metadata.symbol);
        if (
          !prev ||
          nextEntry.metadata.last_synced_at > prev.metadata.last_synced_at ||
          (nextEntry.metadata.last_synced_at === prev.metadata.last_synced_at &&
            nextEntry.metadata.row_count > prev.metadata.row_count)
        ) {
          entries.set(metadata.symbol, nextEntry);
        }
      }
    } finally {
      db.close();
    }
  }

  return entries;
}

function escapeRegExp(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function checkWranglerConfigForPlaceholderId(binding) {
  if (!fs.existsSync(WRANGLER_CONFIG_PATH)) return false;
  const raw = fs.readFileSync(WRANGLER_CONFIG_PATH, 'utf8');
  const escaped = escapeRegExp(binding);
  const pattern = new RegExp(
    `\\{[^{}]*"binding"\\s*:\\s*"${escaped}"[^{}]*"id"\\s*:\\s*"${PLACEHOLDER_NS_ID}"[^{}]*\\}`,
    'm'
  );
  return pattern.test(raw);
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function chunkForBulkPut(records) {
  const batches = [];
  let current = [];
  let currentBytes = 2; // "[]"

  for (const rec of records) {
    const entry = {
      key: rec.key,
      value: rec.value,
      metadata: rec.metadata,
    };
    const size = Buffer.byteLength(JSON.stringify(entry), 'utf8') + 1;
    if (current.length > 0 && currentBytes + size > MAX_BATCH_BYTES) {
      batches.push(current);
      current = [];
      currentBytes = 2;
    }
    current.push(entry);
    currentBytes += size;
  }

  if (current.length > 0) {
    batches.push(current);
  }
  return batches;
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const records = [...readFromLocalWranglerKv(DEFAULT_WRANGLER_KV_DIR).values()].sort((a, b) =>
    a.metadata.symbol.localeCompare(b.metadata.symbol)
  );

  if (records.length === 0) {
    console.error(`No cached tickers found in ${DEFAULT_WRANGLER_KV_DIR}.`);
    process.exit(1);
  }

  const totalBars = records.reduce((acc, r) => acc + r.metadata.row_count, 0);
  const totalBytes = records.reduce((acc, r) => acc + Buffer.byteLength(r.value, 'utf8'), 0);

  console.log(
    `\nPrepared ${records.length} tickers (${totalBars.toLocaleString()} daily bars, ${formatBytes(totalBytes)} JSON) for KV seed:`
  );
  for (const r of records) {
    const m = r.metadata;
    console.log(
      `  ${m.symbol.padEnd(8)} ${String(m.row_count).padStart(5)} bars  ${m.first_date} -> ${m.last_date}  (${formatBytes(Buffer.byteLength(r.value, 'utf8')).padStart(8)})  [${r.source}]`
    );
  }

  if (opts.outPath) {
    const payload = records.map(({ key, value, metadata }) => ({ key, value, metadata }));
    fs.writeFileSync(opts.outPath, JSON.stringify(payload));
    console.log(`\nWrote bulk payload to ${opts.outPath}`);
  }

  if (opts.dryRun) {
    console.log('\nDry run complete (no KV writes performed).');
    return;
  }

  if (
    opts.mode === 'remote' &&
    !opts.namespaceId &&
    checkWranglerConfigForPlaceholderId(opts.binding)
  ) {
    console.error(
      `\nError: "${opts.binding}" in wrangler.jsonc still has the placeholder id "${PLACEHOLDER_NS_ID}".\n` +
        `Create your Cloudflare KV namespace first:\n\n` +
        `  npx wrangler kv namespace create ${opts.binding}\n\n` +
        `Paste the returned id into wrangler.jsonc, then re-run:\n\n` +
        `  npm run seed:cf\n\n` +
        `(Or test locally right now with: npm run seed:cf -- --local)`
    );
    process.exit(1);
  }

  const batches = chunkForBulkPut(records);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'portfolio-kv-seed-'));
  let exitCode = 0;

  try {
    console.log(
      `\nUploading ${records.length} keys in ${batches.length} batch(es) to ${opts.mode.toUpperCase()} Cloudflare KV...`
    );

    const wranglerBin = path.join(ROOT_DIR, 'node_modules', '.bin', 'wrangler');
    const cmd = fs.existsSync(wranglerBin) ? wranglerBin : 'npx';
    const basePrefix = fs.existsSync(wranglerBin) ? [] : ['--no-install', 'wrangler'];

    for (let idx = 0; idx < batches.length; idx++) {
      const batch = batches[idx];
      const batchFile = path.join(tmpDir, `batch-${idx + 1}.json`);
      fs.writeFileSync(batchFile, JSON.stringify(batch));

      const args = [...basePrefix, 'kv', 'bulk', 'put', batchFile];
      if (opts.namespaceId) {
        args.push('--namespace-id', opts.namespaceId);
      } else {
        args.push('--binding', opts.binding);
      }
      if (opts.preview) {
        args.push('--preview');
      }
      args.push(opts.mode === 'local' ? '--local' : '--remote');

      const res = spawnSync(cmd, args, {
        cwd: ROOT_DIR,
        stdio: 'inherit',
      });

      if (res.status !== 0) {
        exitCode = res.status ?? 1;
        break;
      }
    }

    if (exitCode === 0) {
      console.log(
        `\nSeeded ${records.length} tickers (${totalBars.toLocaleString()} daily bars) to ${opts.mode} KV successfully.`
      );
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }

  if (exitCode !== 0) {
    process.exit(exitCode);
  }
}

main();
