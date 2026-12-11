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

import fs from 'node:fs';
import path from 'node:path';
import {
  chunkForBulkPut,
  DEFAULT_WRANGLER_KV_DIR,
  formatBytes,
  readLocalWranglerKvEntries,
  requireFlagValue,
  runWranglerBulkPut,
} from './kv-utils.mjs';
import { isValidRealKvNamespaceId, resolveKvNamespaceId } from './wrangler-env.mjs';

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

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const records = [...readLocalWranglerKvEntries(DEFAULT_WRANGLER_KV_DIR).values()].sort((a, b) =>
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

  const effectiveNamespaceId = resolveKvNamespaceId({
    explicitId: opts.namespaceId,
    binding: opts.binding,
  });

  if (opts.mode === 'remote' && !isValidRealKvNamespaceId(effectiveNamespaceId)) {
    console.error(
      `\nError: CLOUDFLARE_KV_NAMESPACE_ID is not set (and --namespace-id was not provided).\n` +
        `Create your Cloudflare KV namespace first:\n\n` +
        `  npx wrangler kv namespace create ${opts.binding}\n\n` +
        `Set CLOUDFLARE_KV_NAMESPACE_ID in .env (see .env.example), then re-run:\n\n` +
        `  npm run seed:cf\n\n` +
        `(Or test locally right now with: npm run seed:cf -- --local)`
    );
    process.exit(1);
  }

  const batchCount = chunkForBulkPut(records).length;
  console.log(
    `\nUploading ${records.length} keys in ${batchCount} batch(es) to ${opts.mode.toUpperCase()} Cloudflare KV...`
  );

  const { exitCode } = runWranglerBulkPut(records, {
    mode: opts.mode,
    binding: opts.binding,
    namespaceId: effectiveNamespaceId,
    preview: opts.preview,
    tmpPrefix: 'portfolio-kv-seed-',
  });

  if (exitCode !== 0) {
    process.exit(exitCode);
  }

  console.log(
    `\nSeeded ${records.length} tickers (${totalBars.toLocaleString()} daily bars) to ${opts.mode} KV successfully.`
  );
}

main();
