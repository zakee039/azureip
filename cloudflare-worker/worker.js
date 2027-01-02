const MAX_BODY_BYTES = 2 * 1024 * 1024;
const GROUP_ID = "[A-Za-z0-9_-]{1,64}";
const TOKEN = /^[A-Za-z0-9_-]{32,128}$/;
const ADMIN_ROUTE = new RegExp("^/api/sub/(" + GROUP_ID + ")$");
const PUBLIC_ROUTE = new RegExp("^/s/(" + GROUP_ID + ")(?:/([A-Za-z0-9_-]+))?$");
const NO_CACHE = { "Cache-Control": "no-store", "Referrer-Policy": "no-referrer" };

const encoder = new TextEncoder();

function json(data, status = 200) {
  return Response.json(data, { status, headers: NO_CACHE });
}

function error(status, code) {
  return json({ ok: false, error: code }, status);
}

function notFound() {
  return new Response(null, { status: 404, headers: NO_CACHE });
}

function toBase64(bytes) {
  let binary = "";
  for (let begin = 0; begin < bytes.length; begin += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(begin, begin + 0x8000));
  }
  return btoa(binary);
}

function fromBase64(value) {
  return Uint8Array.from(atob(value), (character) => character.charCodeAt(0));
}

function hash(value) {
  return crypto.subtle.digest("SHA-256", encoder.encode(value));
}

async function isAdmin(request, env) {
  const token = request.headers.get("Authorization")?.match(/^Bearer ([!-~]{16,256})$/i)?.[1];
  if (!token || typeof env.ADMIN_TOKEN !== "string") return false;
  const [actual, expected] = await Promise.all([hash(token), hash(env.ADMIN_TOKEN)]);
  return crypto.subtle.timingSafeEqual(actual, expected);
}

async function encryptionKey(env) {
  const bytes = fromBase64(env.ENCRYPTION_KEY ?? "");
  if (bytes.length !== 32) throw new Error("Invalid encryption key");
  return crypto.subtle.importKey("raw", bytes, "AES-GCM", false, ["encrypt", "decrypt"]);
}

function cipherOptions(groupId, iv) {
  return { name: "AES-GCM", iv, additionalData: encoder.encode(groupId) };
}

async function readJson(request) {
  if (Number(request.headers.get("Content-Length")) > MAX_BODY_BYTES) {
    return null;
  }
  if (!request.body) return undefined;
  const reader = request.body.getReader();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let raw = "";
  let bytes = 0;
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      if (bytes > MAX_BODY_BYTES) {
        await reader.cancel();
        return null;
      }
      raw += decoder.decode(value, { stream: true });
    }
    const body = JSON.parse(raw + decoder.decode());
    return body && typeof body === "object" ? body : undefined;
  } catch {
    await reader.cancel().catch(() => {});
    return undefined;
  }
}

async function adminSubscription(request, env, groupId) {
  const key = "sub:" + groupId;

  if (request.method === "GET") {
    const record = await env.SUBS_KV.get(key, "json");
    if (!record) return error(404, "not_found");
    const { name, size, updated_at } = record;
    return json({ ok: true, group_id: groupId, name, size, updated_at, has_token: true });
  }

  if (request.method === "DELETE") {
    await env.SUBS_KV.delete(key);
    return json({ ok: true, group_id: groupId });
  }

  if (request.method !== "PUT") return error(405, "method_not_allowed");
  const body = await readJson(request);
  if (body === null) return error(413, "payload_too_large");
  if (!body) return error(400, "invalid_json");
  if (typeof body.content !== "string" || !body.content.trim()) {
    return error(400, "empty_content");
  }
  if (typeof body.token !== "string" || !TOKEN.test(body.token)) {
    return error(400, "invalid_token");
  }

  const name = typeof body.name === "string" ? body.name.trim().toWellFormed() : "";
  if (Array.from(name).length > 64 || /[\x00-\x1f\x7f]/.test(name)) {
    return error(400, "invalid_name");
  }

  const iv = crypto.getRandomValues(new Uint8Array(12));
  const plaintext = encoder.encode(body.content);
  const [ciphertext, tokenHash] = await Promise.all([
    crypto.subtle.encrypt(cipherOptions(groupId, iv), await encryptionKey(env), plaintext),
    hash(body.token),
  ]);
  const updated_at = new Date().toISOString();
  const record = {
    name: name || groupId,
    size: plaintext.byteLength,
    updated_at,
    token_hash: toBase64(new Uint8Array(tokenHash)),
    iv: toBase64(iv),
    ciphertext: toBase64(new Uint8Array(ciphertext)),
  };
  // Store authorization and ciphertext in one KV write.
  try {
    await env.SUBS_KV.put(key, JSON.stringify(record));
  } catch (err) {
    if (/\b429\b/.test(String(err))) return error(429, "kv_write_limit");
    throw err;
  }
  return json({ ok: true, group_id: groupId, size: record.size, updated_at, encrypted: true });
}

async function publicSubscription(request, env, groupId, token) {
  if (!TOKEN.test(token)) return notFound();
  const record = await env.SUBS_KV.get("sub:" + groupId, "json");
  if (!record || !crypto.subtle.timingSafeEqual(await hash(token), fromBase64(record.token_hash))) {
    return notFound();
  }
  const headers = {
    ...NO_CACHE,
    "Content-Type": "text/yaml; charset=utf-8",
    "Profile-Update-Interval": "1",
    "Profile-Title": "base64:" + toBase64(encoder.encode(record.name)),
    "Content-Disposition": 'attachment; filename="' + groupId + '.yaml"',
    "X-Content-Type-Options": "nosniff",
  };
  if (request.method === "HEAD") return new Response(null, { headers });
  const plain = await crypto.subtle.decrypt(
    cipherOptions(groupId, fromBase64(record.iv)),
    await encryptionKey(env),
    fromBase64(record.ciphertext),
  );
  return new Response(plain, { headers });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.protocol !== "https:") return notFound();
    const admin = url.pathname.match(ADMIN_ROUTE);
    const health = url.pathname === "/api/health" && request.method === "GET";
    try {
      if (admin || health) {
        if (!(await isAdmin(request, env))) return error(401, "unauthorized");
        if (health) {
          const encryption = await encryptionKey(env).then(() => true, () => false);
          return json({ ok: true, service: "azureip-subs", encryption, kv_bound: Boolean(env.SUBS_KV) });
        }
        return await adminSubscription(request, env, admin[1]);
      }

      const subscription = url.pathname.match(PUBLIC_ROUTE);
      if (subscription && (request.method === "GET" || request.method === "HEAD")) {
        const token = subscription[2] ?? url.searchParams.get("token") ?? "";
        return await publicSubscription(request, env, subscription[1], token);
      }
      return notFound();
    } catch {
      return error(500, "internal_error");
    }
  },
};
