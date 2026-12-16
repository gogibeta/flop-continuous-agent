// prompt-gen.test.mjs — unit tests for the research prompt
// generator. Mock fetch only; no network, no real key.
// Run: node --test agent/bridges/prompt-gen.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { buildMessages, generateResearchPrompt, rankModels, validatePrompt } from './prompt-gen.mjs';

const FALLBACK = 'Pool fallback prompt that must survive every API failure unchanged.';
const VALID = [
  'Research how a city of 800,000 should sequence flood defences over the next twenty years.',
  'Model three strategies quantitatively: raised levees, upstream wetland restoration, and',
  'managed retreat from the lowest districts. For each, estimate capital cost, maintenance,',
  'expected annual flood damage avoided, and who bears the residual risk when a one-in-two-',
  'hundred-year storm arrives in year three instead of year thirty. Compare the strategies',
  'under discount rates of 2% and 5%, examine how sediment starvation and land subsidence',
  'change the arithmetic over time, and identify the failure mode each strategy hides best.',
  'End with a phased recommendation and the monitoring signals that should trigger a switch.',
  'Structure your answer with clear headings, in about 1,200 words.',
].join(' ');
const ENV = { HMS_API_KEY: 'test-key-not-real' };
const noSleep = async () => {};

function okResponse(content) {
  return {
    ok: true,
    status: 200,
    headers: { get: () => null },
    json: async () => ({ choices: [{ message: { content } }] }),
  };
}
function errResponse(status) {
  return { ok: false, status, headers: { get: () => null }, json: async () => ({}) };
}

test('success: returns api prompt, posts model + bearer key to /chat/completions', async () => {
  const calls = [];
  const fetchImpl = async (url, opts) => { calls.push({ url, opts }); return okResponse(VALID); };
  const r = await generateResearchPrompt({
    kind: 'initial', topic: 'flood defences', fallback: FALLBACK, env: ENV, fetchImpl, sleepImpl: noSleep,
  });
  assert.equal(r.source, 'api');
  assert.equal(r.prompt, VALID);
  assert.equal(r.attempts, 1);
  assert.ok(r.latencyMs >= 0);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, 'https://100milionseek.top/v1/chat/completions');
  assert.equal(calls[0].opts.headers.Authorization, 'Bearer test-key-not-real');
  const body = JSON.parse(calls[0].opts.body);
  assert.equal(body.model, 'deepseek-v4.1-flash-free');
  assert.equal(body.messages.length, 2);
});

test('retry then success: 429 is retried with backoff', async () => {
  let n = 0;
  const sleeps = [];
  const fetchImpl = async () => (++n === 1 ? errResponse(429) : okResponse(VALID));
  const r = await generateResearchPrompt({
    kind: 'initial', topic: 't', fallback: FALLBACK, env: ENV, fetchImpl,
    sleepImpl: async (ms) => { sleeps.push(ms); },
  });
  assert.equal(r.source, 'api');
  assert.equal(r.attempts, 2);
  assert.deepEqual(sleeps, [1000]);
});

test('timeout: capped per attempt, retries bounded, then fallback', async () => {
  const fetchImpl = (url, opts) => new Promise((_, reject) => {
    opts.signal.addEventListener('abort', () => {
      const e = new Error('aborted'); e.name = 'AbortError'; reject(e);
    });
  });
  const r = await generateResearchPrompt({
    kind: 'followup', topic: 't', priorReply: 'reply', fallback: FALLBACK,
    env: { ...ENV, HMS_RETRIES: '1' }, fetchImpl, timeoutMs: 20, sleepImpl: noSleep,
  });
  assert.equal(r.source, 'fallback');
  assert.equal(r.prompt, FALLBACK);
  assert.equal(r.attempts, 2);
});

test('invalid output: fence/preamble/short all fall back without retry', async () => {
  for (const content of ['```\n' + VALID + '\n```', 'Here is your prompt: ' + VALID, 'Write about floods.']) {
    let n = 0;
    const fetchImpl = async () => { n++; return okResponse(content); };
    const r = await generateResearchPrompt({
      kind: 'initial', topic: 't', fallback: FALLBACK, env: ENV, fetchImpl, sleepImpl: noSleep,
    });
    assert.equal(r.source, 'fallback');
    assert.equal(r.prompt, FALLBACK);
    assert.equal(r.attempts, 1);
    assert.equal(n, 1);
  }
});

test('no key / placeholder key: fallback with zero attempts, fetch never called', async () => {
  let n = 0;
  const fetchImpl = async () => { n++; return okResponse(VALID); };
  for (const env of [{}, { HMS_API_KEY: '' }, { HMS_API_KEY: 'PLACE_YOUR_HMS_KEY_HERE' }]) {
    const r = await generateResearchPrompt({
      kind: 'initial', topic: 't', fallback: FALLBACK, env, fetchImpl, sleepImpl: noSleep,
    });
    assert.equal(r.source, 'fallback');
    assert.equal(r.prompt, FALLBACK);
    assert.equal(r.attempts, 0);
  }
  assert.equal(n, 0);
});

test('non-retryable HTTP error falls back immediately', async () => {
  const fetchImpl = async () => errResponse(401);
  const r = await generateResearchPrompt({
    kind: 'initial', topic: 't', fallback: FALLBACK, env: ENV, fetchImpl, sleepImpl: noSleep,
  });
  assert.equal(r.source, 'fallback');
  assert.equal(r.attempts, 1);
});

test('validatePrompt appends the structured word-count instruction when missing', () => {
  const bare = VALID.replace(' Structure your answer with clear headings, in about 1,200 words.', '');
  const v = validatePrompt(bare);
  assert.equal(v.ok, true);
  assert.match(v.prompt, /1,200 words/);
  assert.match(v.prompt, /headings/);
  assert.equal(validatePrompt('x'.repeat(4001)).ok, false);
  assert.equal(validatePrompt(null).ok, false);
});

test('buildMessages: followup truncates prior reply to 3000 chars and names topic', () => {
  const msgs = buildMessages({
    kind: 'followup', topic: 'ocean tides', priorReply: 'y'.repeat(5000), fallback: FALLBACK,
  });
  assert.equal(msgs[0].role, 'system');
  assert.match(msgs[1].content, /ocean tides/);
  assert.ok(msgs[1].content.includes('y'.repeat(3000)));
  assert.ok(!msgs[1].content.includes('y'.repeat(3001)));
  const initial = buildMessages({ kind: 'initial', topic: 'ocean tides', fallback: FALLBACK });
  assert.match(initial[1].content, /ocean tides/);
});

test('bitllm fallback: primary 503s, bitllm best model order wins', async () => {
  const calls=[];
  const fetchImpl=async(url,opts)=>{calls.push(url);
    if(url.includes('100milionseek')) return errResponse(503);
    const body=JSON.parse(opts.body);
    return body.model==='best-model' ? okResponse(VALID) : errResponse(404);};
  const r=await generateResearchPrompt({kind:'initial',topic:'t',fallback:FALLBACK,
    env:{...ENV,HMS_RETRIES:'0',BITLLM_BASE_URL:'http://127.0.0.1:7778/v1',BITLLM_MODELS:'best-model,second'},
    fetchImpl,sleepImpl:noSleep,totalTimeoutMs:5000});
  assert.equal(r.source,'bitllm'); assert.equal(r.prompt,VALID);
  assert.ok(calls.some(u=>u.includes('127.0.0.1:7778')));
});
test('bitllm discovery: /models ranked best-first, pool if all fail', async () => {
  assert.deepEqual(rankModels(['llama-8b','tee/deepseek-v4','qwen-32b'])[0],'tee/deepseek-v4');
  const fetchImpl=async(url)=> url.endsWith('/models')
    ? {ok:true,status:200,headers:{get:()=>null},json:async()=>({data:[{id:'llama-8b'},{id:'qwen-32b'}]})}
    : errResponse(503);
  const r=await generateResearchPrompt({kind:'initial',topic:'t',fallback:FALLBACK,
    env:{BITLLM_BASE_URL:'http://127.0.0.1:7778/v1'},fetchImpl,sleepImpl:noSleep,totalTimeoutMs:5000,timeoutMs:100});
  assert.equal(r.source,'fallback'); assert.equal(r.prompt,FALLBACK);
});
