// prompt-gen.mjs — automated research-question maker for multi-turn
// FLOP sessions (17 Dec 2026). Calls a free OpenAI-compatible chat
// API (default https://100milionseek.top/v1, model
// deepseek-v4.1-flash-free, key from env HMS_API_KEY) to write the
// next meaningful, compute-intensive research task: the initial
// prompt from a topic, and each follow-up from the miner's actual
// previous reply.
//
// Hard safety shape (live evidence: health OK but keyed calls
// timed out >90s with the upstream saturated): generation is
// ALWAYS capped-timeout + fallback. Every attempt has an
// AbortController timeout, retries are bounded with backoff, an
// optional total budget caps attempts+backoff together, and ANY
// failure (no key, timeout, HTTP error, invalid output) returns
// the inbuilt pool fallback prompt instead of throwing. The
// caller can therefore never block or strand a channel on this
// API. The key and generated/fallback prompt text are never
// logged here; callers log source/attempts/latency only.

export const DEFAULT_BASE_URL = 'https://100milionseek.top/v1';
export const DEFAULT_MODEL = 'deepseek-v4.1-flash-free';
// Fallback provider (BitLLM): any OpenAI-compatible gateway the
// operator runs/points at, configured purely by env
// (BITLLM_BASE_URL / BITLLM_API_KEY / BITLLM_MODELS). No base
// URL configured = provider skipped, pool fallback unchanged.
export const BITLLM_MAX_MODELS = 3;
export const MIN_PROMPT_CHARS = 400;
export const MAX_PROMPT_CHARS = 4000;
export const PRIOR_REPLY_EXCERPT_CHARS = 3000;

const RETRYABLE_STATUS = new Set([429, 502, 503]);
const OUTPUT_INSTRUCTION =
  'Structure your answer with clear headings and supporting analysis, in about 1,200 words.';

function cleanTopic(topic) {
  return String(topic || '').replace(/\s+/g, ' ').trim().slice(0, 300);
}

function excerpt(text, max) {
  const s = String(text || '').trim();
  return s.length > max ? s.slice(0, max) : s;
}

/// Pure: build the chat messages that ask the API model to WRITE
/// one research-task prompt (not to answer it). kind is
/// 'initial' (from topic) or 'followup' (from the miner's prior
/// reply, truncated to 3000 chars). Exported for tests.
export function buildMessages({ kind = 'initial', topic = '', priorReply = '', fallback = '' } = {}) {
  const system = [
    'You write exactly one research-task prompt for a capable large language model.',
    'Output ONLY the prompt text itself: no preamble, no explanation, no markdown fences, no surrounding quotes.',
    'The prompt must be a meaningful, compute-intensive research task: a concrete scenario,',
    'multi-step reasoning, quantitative estimates or worked calculations, trade-off comparison,',
    'edge cases and failure modes, and a clear deliverable. Never ask for repetition, filler,',
    'or padding; the length must come from substance.',
    'The prompt must explicitly request a structured answer with clear headings in about',
    '1,100-1,300 words. Aim for a prompt of roughly 1,000-1,800 characters.',
  ].join(' ');
  const t = cleanTopic(topic);
  let user;
  if (kind === 'followup') {
    user = [
      t ? `Topic: ${t}.` : 'Continue the research thread below.',
      'The model just gave this reply to the previous turn:',
      '---',
      excerpt(priorReply, PRIOR_REPLY_EXCERPT_CHARS) || '(no reply text available)',
      '---',
      'Write the NEXT prompt in this conversation. It must build directly on that reply:',
      'challenge its weakest claim, demand the missing quantification, test its central',
      'assumption against a hard case, or extend it into a concrete design/experiment.',
      'Refer to the previous answer so the model uses the conversation history.',
      'Request a structured answer with clear headings in about 1,100-1,300 words.',
    ].join('\n');
  } else {
    user = [
      t
        ? `Write an initial research-task prompt on this topic: ${t}.`
        : 'Choose a substantive topic in science, engineering, economics, or history and write an initial research-task prompt on it.',
      fallback
        ? `Take a fresh angle; do not copy this existing pool prompt, which is only a quality reference: ${excerpt(fallback, 600)}`
        : '',
      'Give the model a concrete scenario with numbers to work with, ask it to compare',
      'alternatives quantitatively, surface failure modes, and end with a recommendation',
      'or testable conclusion. Request a structured answer with clear headings in about',
      '1,100-1,300 words.',
    ].filter(Boolean).join('\n');
  }
  return [
    { role: 'system', content: system },
    { role: 'user', content: user },
  ];
}

/// Pure: validate/normalise a candidate prompt from the API.
/// Returns { ok, prompt, reason }. Rules: 400-4000 chars, no
/// markdown fences, no chat preamble ("Here is...", "Sure..."),
/// must read as a task (broad task-verb check), and must request
/// ~1,100-1,300 structured words — that instruction is appended
/// when missing (if it still fits the length cap) rather than
/// rejecting an otherwise good prompt.
export function validatePrompt(text) {
  if (typeof text !== 'string') return { ok: false, prompt: null, reason: 'not_a_string' };
  let prompt = text.trim();
  // Unwrap one pair of surrounding quotes some models add.
  if (prompt.length >= 2
    && ((prompt.startsWith('"') && prompt.endsWith('"'))
      || (prompt.startsWith('“') && prompt.endsWith('”')))) {
    prompt = prompt.slice(1, -1).trim();
  }
  if (!prompt) return { ok: false, prompt: null, reason: 'empty' };
  if (prompt.includes('```')) return { ok: false, prompt: null, reason: 'markdown_fence' };
  if (/^(here(?:'s| is)|sure\b|certainly\b|below is|prompt\s*:|of course\b|great question\b)/i.test(prompt)) {
    return { ok: false, prompt: null, reason: 'preamble' };
  }
  if (prompt.length < MIN_PROMPT_CHARS) return { ok: false, prompt: null, reason: 'too_short' };
  if (prompt.length > MAX_PROMPT_CHARS) return { ok: false, prompt: null, reason: 'too_long' };
  if (!/\b(research|analy[sz]e|investigate|evaluate|compare|design|explain|write|assess|examine|develop|propose|calculate|estimate|critique|test|build|plan|derive|model)\b/i.test(prompt)) {
    return { ok: false, prompt: null, reason: 'not_a_task' };
  }
  const hasWordTarget = /\b1[,.]?(?:100|150|200|250|300)\b[^\n]{0,24}\bwords?\b/i.test(prompt)
    || /\bwords?\b[^\n]{0,24}\b1[,.]?(?:100|150|200|250|300)\b/i.test(prompt);
  const hasStructure = /\b(structured|headings?|sections?|subheadings?)\b/i.test(prompt);
  if (!hasWordTarget || !hasStructure) {
    const appended = `${prompt}\n\n${OUTPUT_INSTRUCTION}`;
    if (appended.length > MAX_PROMPT_CHARS) {
      return { ok: false, prompt: null, reason: 'no_output_instruction' };
    }
    prompt = appended;
  }
  return { ok: true, prompt, reason: null };
}

function parseRetries(env) {
  const n = Number(env?.HMS_RETRIES);
  if (!Number.isFinite(n)) return 2;
  return Math.min(5, Math.max(0, Math.floor(n)));
}

function isUsableKey(key) {
  return typeof key === 'string' && key.trim().length > 0 && !/^PLACE_YOUR/i.test(key.trim());
}

function contentOf(data) {
  const content = data?.choices?.[0]?.message?.content;
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content.map((part) => (typeof part === 'string' ? part : part?.text || '')).join('');
  }
  return '';
}

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/// Pure: rank model ids best-first for prompt writing. Explicit
/// BITLLM_MODELS order always wins (handled by caller); this
/// heuristic only orders a /models listing: sealed/tee first,
/// then family quality, then larger parameter count in the id.
export function rankModels(ids) {
  const score = (id) => {
    const s = String(id).toLowerCase();
    let v = 0;
    if (s.startsWith('tee/')) v += 1000;
    if (s.includes('deepseek')) v += 500;
    else if (s.includes('glm')) v += 400;
    else if (s.includes('qwen')) v += 300;
    else if (s.includes('llama')) v += 200;
    const m = s.match(/(\d+(?:\.\d+)?)\s*b\b/);
    if (m) v += Math.min(Number(m[1]), 999);
    if (s.includes('flash') || s.includes('mini') || s.includes('small')) v -= 50;
    return v;
  };
  return [...new Set((ids || []).map(String).filter(Boolean))]
    .sort((a, b) => score(b) - score(a) || a.localeCompare(b));
}

function parseModelList(env) {
  return String(env?.BITLLM_MODELS || '').split(',').map((x) => x.trim()).filter(Boolean);
}

/// One provider attempt loop. Never throws. Returns
/// { prompt|null, attempts } — null means try next provider.
async function tryProvider({ baseUrl, key, models, messages, retries, perAttemptMs, deadline, fetchImpl, sleepImpl }) {
  let attempts = 0; let reason = 'no_attempt';
  for (const model of models.slice(0, BITLLM_MAX_MODELS)) {
    for (let attempt = 0; attempt <= retries; attempt++) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) return { prompt: null, attempts, reason: 'budget_exhausted' };
      attempts++;
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), Math.min(perAttemptMs, remaining));
      let retryable = false;
      let retryAfterMs = null;
      try {
        const headers = { 'Content-Type': 'application/json' };
        if (isUsableKey(key)) headers.Authorization = `Bearer ${key.trim()}`;
        const res = await fetchImpl(`${baseUrl}/chat/completions`, {
          method: 'POST', headers,
          body: JSON.stringify({ model, messages, temperature: 0.7, max_tokens: 700 }),
          signal: controller.signal,
        });
        if (res?.ok) {
          const data = await res.json().catch(() => null);
          const verdict = validatePrompt(contentOf(data));
          if (verdict.ok) return { prompt: verdict.prompt, attempts, reason: null };
          reason = `invalid:${verdict.reason}`;
          break; // invalid output: next model/provider, no retry
        }
        const status = Number(res?.status) || 0; reason = `http_${status}`;
        retryable = RETRYABLE_STATUS.has(status);
        const retryAfter = Number(res?.headers?.get?.('retry-after'));
        if (Number.isFinite(retryAfter) && retryAfter > 0) retryAfterMs = Math.min(retryAfter * 1000, 10_000);
        if (!retryable) break; // e.g. model unavailable: next model
      } catch (e) {
        reason = e?.name === 'AbortError' ? 'timeout' : 'network_error';
        retryable = true;
      } finally { clearTimeout(timer); }
      if (!retryable || attempt >= retries) break;
      const backoff = retryAfterMs ?? Math.min(1000 * 2 ** attempt, 8000);
      if (Date.now() + backoff >= deadline) return { prompt: null, attempts, reason };
      await sleepImpl(backoff);
    }
  }
  return { prompt: null, attempts, reason };
}

async function discoverModels({ baseUrl, key, perAttemptMs, deadline, fetchImpl }) {
  const remaining = deadline - Date.now();
  if (remaining <= 0) return [];
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), Math.min(perAttemptMs, remaining));
  try {
    const headers = {};
    if (isUsableKey(key)) headers.Authorization = `Bearer ${key.trim()}`;
    const res = await fetchImpl(`${baseUrl}/models`, { method: 'GET', headers, signal: controller.signal });
    if (!res?.ok) return [];
    const data = await res.json().catch(() => null);
    const ids = (data?.data || []).map((m) => m?.id).filter(Boolean);
    return rankModels(ids).slice(0, BITLLM_MAX_MODELS);
  } catch { return []; } finally { clearTimeout(timer); }
}

/// Generate one research prompt via provider chain, or return
/// the pool fallback. Chain: primary (100milionseek, source
/// 'api') -> BitLLM fallback gateway best-model order (source
/// 'bitllm') -> inbuilt pool (source 'fallback'). Never throws.
/// Total budget is split so a saturated primary cannot starve
/// the fallback: primary gets 55% of totalTimeoutMs when a
/// fallback is configured. Returns
/// { prompt, source, attempts, latencyMs }.
export async function generateResearchPrompt({
  kind = 'initial', topic = '', priorReply = '', fallback = '',
  env = process.env, fetchImpl = globalThis.fetch,
  timeoutMs = 30_000, totalTimeoutMs = null, sleepImpl = defaultSleep,
} = {}) {
  const started = Date.now();
  const done = (prompt, source, attempts, reason = null) => ({ prompt, source, attempts, latencyMs: Date.now() - started, reason });
  if (typeof fetchImpl !== 'function') return done(fallback, 'fallback', 0, 'no_fetch');
  const perAttemptMs = Math.max(1, Number(timeoutMs) || 30_000);
  const deadline = totalTimeoutMs ? started + Math.max(1, Number(totalTimeoutMs)) : Infinity;
  const messages = buildMessages({ kind, topic, priorReply, fallback });
  const bitllmBase = String(env?.BITLLM_BASE_URL || '').replace(/\/+$/, '');
  const bitllmConfigured = !!bitllmBase && !/PLACE_YOUR/i.test(bitllmBase);
  let attempts = 0; let reason = isUsableKey(env?.HMS_API_KEY) ? null : 'no_key';

  if (isUsableKey(env?.HMS_API_KEY)) {
    const primaryDeadline = bitllmConfigured && Number.isFinite(deadline)
      ? started + Math.floor((deadline - started) * 0.55) : deadline;
    const r = await tryProvider({
      baseUrl: String(env?.HMS_BASE_URL || DEFAULT_BASE_URL).replace(/\/+$/, ''),
      key: env.HMS_API_KEY, models: [String(env?.HMS_MODEL || DEFAULT_MODEL)],
      messages, retries: parseRetries(env), perAttemptMs,
      deadline: primaryDeadline, fetchImpl, sleepImpl,
    });
    attempts += r.attempts; reason = r.reason;
    if (r.prompt) return done(r.prompt, 'api', attempts);
  }

  if (bitllmConfigured) {
    let models = parseModelList(env);
    if (!models.length) {
      models = await discoverModels({
        baseUrl: bitllmBase, key: env?.BITLLM_API_KEY, perAttemptMs, deadline, fetchImpl,
      });
    }
    if (models.length) {
      const r = await tryProvider({
        baseUrl: bitllmBase, key: env?.BITLLM_API_KEY, models,
        messages, retries: 1, perAttemptMs, deadline, fetchImpl, sleepImpl,
      });
      attempts += r.attempts; reason = r.reason;
      if (r.prompt) return done(r.prompt, 'bitllm', attempts);
    }
  }
  return done(fallback, 'fallback', attempts, reason || 'fallback');
}
