import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

export const ROOT_DIR = path.resolve(__dirname, '..');
export const WRANGLER_CONFIG_PATH = path.join(ROOT_DIR, 'wrangler.jsonc');
export const RESOLVED_CONFIG_PATH = path.join(ROOT_DIR, '.wrangler.resolved.json');
export const PLACEHOLDER_KV_NAMESPACE_ID = '00000000000000000000000000000000';
const KV_ID_PATTERN = /^[a-f0-9]{32}$/i;

/**
 * Reads a key from `process.env`, falling back to a local gitignored `.env` file in the repo root.
 */
export function readEnvValue(key) {
  const fromProcess = process.env[key]?.trim();
  if (fromProcess) return fromProcess;

  const envPath = path.join(ROOT_DIR, '.env');
  if (!fs.existsSync(envPath)) return null;

  const content = fs.readFileSync(envPath, 'utf8');
  for (const rawLine of content.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    const k = line.slice(0, eq).trim();
    if (k !== key) continue;
    let val = line.slice(eq + 1).trim();
    if (
      (val.startsWith('"') && val.endsWith('"')) ||
      (val.startsWith("'") && val.endsWith("'"))
    ) {
      val = val.slice(1, -1).trim();
    }
    if (val) return val;
  }
  return null;
}

/**
 * Strips `//` and `/* ... *\/` comments from JSONC while preserving string literals (such as URLs).
 */
export function stripJsoncComments(source) {
  let out = '';
  let inString = false;
  let escape = false;

  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    const next = source[i + 1];

    if (inString) {
      out += ch;
      if (escape) {
        escape = false;
      } else if (ch === '\\') {
        escape = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }

    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }

    if (ch === '/' && next === '/') {
      i += 2;
      while (i < source.length && source[i] !== '\n') i++;
      if (i < source.length) out += '\n';
      continue;
    }

    if (ch === '/' && next === '*') {
      i += 2;
      while (i < source.length && !(source[i] === '*' && source[i + 1] === '/')) i++;
      i += 1;
      continue;
    }

    out += ch;
  }

  return out;
}

export function isValidRealKvNamespaceId(id) {
  return Boolean(id && KV_ID_PATTERN.test(id) && id !== PLACEHOLDER_KV_NAMESPACE_ID);
}

/**
 * Resolves the `MARKET_CACHE` KV namespace ID from an explicit CLI override,
 * `CLOUDFLARE_KV_NAMESPACE_ID` (process env or `.env`), or `wrangler.jsonc` if non-placeholder.
 */
export function resolveKvNamespaceId({ explicitId = null, binding = 'MARKET_CACHE' } = {}) {
  if (explicitId) return explicitId.trim();

  const fromEnv = readEnvValue('CLOUDFLARE_KV_NAMESPACE_ID');
  if (fromEnv) return fromEnv;

  if (fs.existsSync(WRANGLER_CONFIG_PATH)) {
    try {
      const parsed = JSON.parse(stripJsoncComments(fs.readFileSync(WRANGLER_CONFIG_PATH, 'utf8')));
      const entry = (parsed.kv_namespaces ?? []).find((ns) => ns.binding === binding);
      if (entry?.id && isValidRealKvNamespaceId(entry.id)) {
        return entry.id;
      }
    } catch {
      // Fall through to null; Wrangler will report config syntax errors directly.
    }
  }
  return null;
}

/**
 * Creates a temporary resolved Wrangler JSON config in the repo root (so relative paths match
 * `wrangler.jsonc`) with `MARKET_CACHE.id` populated from `CLOUDFLARE_KV_NAMESPACE_ID`.
 */
export function prepareWranglerConfig({ requireKvId = false, binding = 'MARKET_CACHE' } = {}) {
  const kvId = resolveKvNamespaceId({ binding });

  if (requireKvId && !isValidRealKvNamespaceId(kvId)) {
    const detail = kvId
      ? `CLOUDFLARE_KV_NAMESPACE_ID ("${kvId}") must be a real 32-character Cloudflare KV namespace ID.`
      : 'CLOUDFLARE_KV_NAMESPACE_ID is not set.';
    throw new Error(
      `${detail}\n` +
        `Create a namespace once with:\n\n` +
        `  npx wrangler kv namespace create ${binding}\n\n` +
        `Then set CLOUDFLARE_KV_NAMESPACE_ID in your local .env (see .env.example) or in GitHub Actions Variables/Secrets.`
    );
  }

  if (!isValidRealKvNamespaceId(kvId)) {
    return { configPath: WRANGLER_CONFIG_PATH, cleanup: () => {} };
  }

  const parsed = JSON.parse(stripJsoncComments(fs.readFileSync(WRANGLER_CONFIG_PATH, 'utf8')));
  let matched = false;
  parsed.kv_namespaces = (parsed.kv_namespaces ?? []).map((ns) => {
    if (ns.binding === binding) {
      matched = true;
      return { ...ns, id: kvId };
    }
    return ns;
  });

  if (!matched) {
    throw new Error(`KV binding "${binding}" not found in wrangler.jsonc.`);
  }

  fs.writeFileSync(RESOLVED_CONFIG_PATH, `${JSON.stringify(parsed, null, 2)}\n`);

  const cleanup = () => {
    try {
      if (fs.existsSync(RESOLVED_CONFIG_PATH)) {
        fs.unlinkSync(RESOLVED_CONFIG_PATH);
      }
    } catch {
      // Best-effort cleanup on exit
    }
  };

  return { configPath: RESOLVED_CONFIG_PATH, cleanup };
}
