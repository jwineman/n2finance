#!/usr/bin/env node
/**
 * TEMPORARY / DISPOSABLE PROXY GENERATOR (completely siloed from the main app).
 *
 * Generates a pre-2019 daily DBMF / SG-CTA proxy CSV (`data/indexes/sg-cta.csv`)
 * from an equal-weighted composite of live public 40-Act managed futures mutual funds
 * on Yahoo Finance (RYMFX 2007+, AQMIX 2010+, PQTIX 2014+, ABYIX 2014+), volatility-scaled
 * and fee-adjusted against ^IRX to match DBMF's ~12% volatility profile.
 *
 * TO REMOVE THIS HACK ONCE YOU HAVE THE REAL SG CTA INDEX CSV:
 *   1. Delete this file: `rm scripts/generate-dbmf-proxy.mjs`
 *   2. Replace `data/indexes/sg-cta.csv` with your real daily `Date,Close` CSV
 *   3. Re-run `npm run import:indexes` (and `-- --remote` for prod)
 *
 * Usage:
 *   node --no-warnings=ExperimentalWarning scripts/generate-dbmf-proxy.mjs
 */

import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT_DIR = path.resolve(__dirname, '..');
const OUT_PATH = path.join(ROOT_DIR, 'data', 'indexes', 'sg-cta.csv');
const DEFAULT_WRANGLER_KV_DIR = path.join(ROOT_DIR, '.wrangler', 'state', 'v3', 'kv');

const CTA_MUTUAL_FUNDS = ['RYMFX', 'AQMIX', 'PQTIX', 'ABYIX'];
const EXCESS_VOL_SCALE = 1.35; // Scales lower-vol mutual fund basket (~8.5% vol) toward DBMF (~12% vol)
const FEE_ADDBACK_ANNUAL = 0.0075; // ~1.60% avg MF ER minus DBMF's 0.85% ER
const YAHOO_UA =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const YAHOO_HOSTS = ['query2.finance.yahoo.com', 'query1.finance.yahoo.com'];
const TIINGO_TOKEN = process.env.TIINGO_TOKEN?.trim() || null;

function readLocalCachedSeries(symbol) {
  const nsObjDir = path.join(DEFAULT_WRANGLER_KV_DIR, 'miniflare-KVNamespaceObject');
  if (!fs.existsSync(nsObjDir)) return null;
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
      const row = db
        .prepare('SELECT blob_id FROM _mf_entries WHERE key = ?')
        .get(`bars:${symbol}`);
      if (!row?.blob_id || !/^[a-f0-9]+$/i.test(String(row.blob_id))) continue;
      for (const dirent of fs.readdirSync(DEFAULT_WRANGLER_KV_DIR, { withFileTypes: true })) {
        if (!dirent.isDirectory() || dirent.name === 'miniflare-KVNamespaceObject') continue;
        const candidate = path.join(
          DEFAULT_WRANGLER_KV_DIR,
          dirent.name,
          'blobs',
          String(row.blob_id)
        );
        if (fs.existsSync(candidate)) {
          const bars = JSON.parse(fs.readFileSync(candidate, 'utf8'));
          return new Map(bars.map((b) => [b.date, b.adj_close]));
        }
      }
    } catch {
      // Ignore unreadable sqlite shards
    } finally {
      db.close();
    }
  }
  return null;
}

async function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function fetchTiingoAdjSeries(symbol, token) {
  const url = `https://api.tiingo.com/tiingo/daily/${encodeURIComponent(symbol)}/prices?startDate=2000-01-01&format=json`;
  const res = await fetch(url, {
    headers: {
      Authorization: `Token ${token}`,
      'Content-Type': 'application/json',
    },
  });
  if (!res.ok) {
    throw new Error(`Tiingo returned HTTP ${res.status} for ${symbol}`);
  }
  const rows = await res.json();
  if (!Array.isArray(rows) || rows.length === 0) {
    throw new Error(`No Tiingo daily data returned for ${symbol}`);
  }
  const byDate = new Map();
  for (const row of rows) {
    const date = typeof row.date === 'string' ? row.date.slice(0, 10) : null;
    const val = row.adjClose ?? row.close;
    if (!date || typeof val !== 'number' || !Number.isFinite(val) || val <= 0) continue;
    byDate.set(date, val);
  }
  console.log(`  [tiingo] ${symbol} (${byDate.size} bars)`);
  return byDate;
}

async function fetchYahooAdjSeries(symbol) {
  const cached = readLocalCachedSeries(symbol);
  if (cached && cached.size > 0) {
    console.log(`  [cache] ${symbol} (${cached.size} bars)`);
    return cached;
  }

  if (TIINGO_TOKEN && !symbol.startsWith('^')) {
    return fetchTiingoAdjSeries(symbol, TIINGO_TOKEN);
  }

  const encoded = symbol.replace(/\^/g, '%5E');
  const period2 = Math.floor(Date.now() / 1000) + 86400;
  let lastErr = null;

  for (let attempt = 0; attempt < 4; attempt++) {
    const host = YAHOO_HOSTS[attempt % YAHOO_HOSTS.length];
    const url = `https://${host}/v8/finance/chart/${encoded}?period1=0&period2=${period2}&interval=1d&includeAdjustedClose=true`;
    const res = await fetch(url, {
      headers: { 'User-Agent': YAHOO_UA, Accept: 'application/json' },
    });
    if (res.status === 429) {
      lastErr = new Error(`Yahoo Finance returned HTTP 429 for ${symbol} on ${host}`);
      await sleep(2500 * (attempt + 1));
      continue;
    }
    if (!res.ok) {
      lastErr = new Error(`Yahoo Finance returned HTTP ${res.status} for ${symbol}`);
      await sleep(800);
      continue;
    }
    const json = await res.json();
    const result = json?.chart?.result?.[0];
    if (!result?.timestamp) {
      throw new Error(`No daily chart data returned for ${symbol}`);
    }
    const gmtoffset = result.meta?.gmtoffset ?? 0;
    const closes = result.indicators?.quote?.[0]?.close ?? [];
    const adjCloses = result.indicators?.adjclose?.[0]?.adjclose ?? [];
    const isYield = symbol.toUpperCase() === '^IRX';

    const byDate = new Map();
    for (let i = 0; i < result.timestamp.length; i++) {
      const val = adjCloses[i] ?? closes[i];
      if (typeof val !== 'number' || !Number.isFinite(val)) continue;
      if (!isYield && val <= 0) continue;
      const date = new Date((result.timestamp[i] + gmtoffset) * 1000).toISOString().slice(0, 10);
      byDate.set(date, val);
    }
    console.log(`  [yahoo] ${symbol} (${byDate.size} bars)`);
    return byDate;
  }
  throw lastErr ?? new Error(`Failed to fetch ${symbol}`);
}

async function main() {
  console.log(`Building temporary CTA proxy from ${CTA_MUTUAL_FUNDS.join(', ')} + ^IRX...`);
  const irxMap = await fetchYahooAdjSeries('^IRX');
  const fundMaps = [];
  for (const sym of CTA_MUTUAL_FUNDS) {
    await sleep(1000);
    fundMaps.push(await fetchYahooAdjSeries(sym));
  }

  // Union of all trading dates across the CTA mutual fund basket
  const dateSet = new Set();
  for (const map of fundMaps) {
    for (const d of map.keys()) dateSet.add(d);
  }
  const dates = [...dateSet].sort();
  if (dates.length < 2) {
    throw new Error('Insufficient dates fetched from CTA mutual funds.');
  }

  let level = 100.0;
  let lastRfPct = 2.0;
  const rows = [{ date: dates[0], close: level }];

  for (let i = 1; i < dates.length; i++) {
    const prevDate = dates[i - 1];
    const date = dates[i];

    const irxPrev = irxMap.get(prevDate);
    if (typeof irxPrev === 'number' && Number.isFinite(irxPrev)) {
      lastRfPct = Math.max(irxPrev, 0);
    }

    const dailyRets = [];
    for (const map of fundMaps) {
      const p0 = map.get(prevDate);
      const p1 = map.get(date);
      if (typeof p0 === 'number' && typeof p1 === 'number' && p0 > 0 && p1 > 0) {
        dailyRets.push(p1 / p0 - 1);
      }
    }
    if (dailyRets.length === 0) continue;

    const avgRet = dailyRets.reduce((sum, r) => sum + r, 0) / dailyRets.length;
    const rfDaily = lastRfPct / 100 / 252;
    const adjustedRet = rfDaily + EXCESS_VOL_SCALE * (avgRet - rfDaily) + FEE_ADDBACK_ANNUAL / 252;

    level *= 1 + adjustedRet;
    if (!Number.isFinite(level) || level <= 0) continue;
    rows.push({ date, close: Number(level.toFixed(6)) });
  }

  const csvLines = ['Date,Close', ...rows.map((r) => `${r.date},${r.close}`)];
  fs.mkdirSync(path.dirname(OUT_PATH), { recursive: true });
  fs.writeFileSync(OUT_PATH, `${csvLines.join('\n')}\n`, 'utf8');

  console.log(
    `\nWrote temporary CTA proxy CSV to ${path.relative(ROOT_DIR, OUT_PATH)}:` +
      `\n  ${rows.length} trading days (${rows[0].date} -> ${rows[rows.length - 1].date})` +
      `\n\nNext: run \`npm run import:indexes\` to load into local KV.` +
      `\nWhen you get the real SG CTA CSV, delete \`scripts/generate-dbmf-proxy.mjs\`, overwrite \`data/indexes/sg-cta.csv\`, and re-run \`npm run import:indexes\`.`
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
