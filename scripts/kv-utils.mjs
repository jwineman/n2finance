/**
 * Shared Cloudflare Wrangler & local Miniflare KV helpers for CLI scripts under `scripts/`.
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { ROOT_DIR } from './wrangler-env.mjs';

export const DEFAULT_WRANGLER_KV_DIR = path.join(ROOT_DIR, '.wrangler', 'state', 'v3', 'kv');
const MAX_BATCH_BYTES = 25 * 1024 * 1024; // Conservative 25 MB per bulk put call
const HEX_BLOB_ID_PATTERN = /^[a-f0-9]+$/i;

export function resolveWranglerCommand() {
  const wranglerBin = path.join(ROOT_DIR, 'node_modules', '.bin', 'wrangler');
  if (fs.existsSync(wranglerBin)) {
    return { cmd: wranglerBin, prefix: [] };
  }
  return { cmd: 'npx', prefix: ['--no-install', 'wrangler'] };
}

export function requireFlagValue(argv, idx, flag) {
  const val = argv[idx];
  if (!val || val.startsWith('-')) {
    console.error(`Missing value for ${flag}`);
    process.exit(1);
  }
  return val;
}

export function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

/**
 * Safely locates a Miniflare KV blob file on disk, rejecting non-hex IDs, symlinks,
 * and paths escaping the namespace's `blobs/` directory.
 */
export function findBlobFile(kvRootDir, blobId) {
  if (typeof blobId !== 'string' || !HEX_BLOB_ID_PATTERN.test(blobId)) {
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

function listLocalKvSqliteFiles(kvRootDir) {
  const nsObjDir = path.join(kvRootDir, 'miniflare-KVNamespaceObject');
  if (!fs.existsSync(nsObjDir)) {
    return [];
  }
  return fs
    .readdirSync(nsObjDir)
    .filter((f) => f.endsWith('.sqlite') && f !== 'metadata.sqlite')
    .map((f) => path.join(nsObjDir, f));
}

export function readLocalWranglerKvEntries(kvRootDir = DEFAULT_WRANGLER_KV_DIR) {
  const entries = new Map();

  for (const sqlitePath of listLocalKvSqliteFiles(kvRootDir)) {
    const db = new DatabaseSync(sqlitePath, { readOnly: true });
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

export function readLocalCachedBars(symbol, kvRootDir = DEFAULT_WRANGLER_KV_DIR) {
  for (const sqlitePath of listLocalKvSqliteFiles(kvRootDir)) {
    const db = new DatabaseSync(sqlitePath, { readOnly: true });
    try {
      const hasTable = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='_mf_entries'")
        .get();
      if (!hasTable) continue;

      const row = db
        .prepare('SELECT blob_id FROM _mf_entries WHERE key = ?')
        .get(`bars:${symbol}`);
      if (!row?.blob_id) continue;

      const blobPath = findBlobFile(kvRootDir, String(row.blob_id));
      if (blobPath) {
        return JSON.parse(fs.readFileSync(blobPath, 'utf8'));
      }
    } catch {
      // Ignore unreadable sqlite shards
    } finally {
      db.close();
    }
  }
  return null;
}

export function chunkForBulkPut(records) {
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

export function runWranglerBulkPut(
  records,
  { mode, binding, namespaceId = null, preview = false, tmpPrefix = 'portfolio-kv-bulk-' }
) {
  const batches = chunkForBulkPut(records);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), tmpPrefix));
  let exitCode = 0;

  try {
    const { cmd, prefix } = resolveWranglerCommand();

    for (let idx = 0; idx < batches.length; idx++) {
      const batchFile = path.join(tmpDir, `batch-${idx + 1}.json`);
      fs.writeFileSync(batchFile, JSON.stringify(batches[idx]));

      const args = [...prefix, 'kv', 'bulk', 'put', batchFile];
      if (namespaceId) {
        args.push('--namespace-id', namespaceId);
      } else {
        args.push('--binding', binding);
      }
      if (preview) {
        args.push('--preview');
      }
      args.push(mode === 'local' ? '--local' : '--remote');

      const res = spawnSync(cmd, args, {
        cwd: ROOT_DIR,
        stdio: 'inherit',
      });

      if (res.status !== 0) {
        exitCode = res.status ?? 1;
        break;
      }
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }

  return { exitCode, batchCount: batches.length };
}
