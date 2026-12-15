import test from 'node:test';
import assert from 'node:assert/strict';
import { summarizeReceiver, observeReceiver } from './keep-receiver.mjs';

const row = { generation: 1, profile: 'Main', visible: true, ms: 0, packetsLost: 2 };
test('max-recv-level exports only two hexadecimal H264 bytes, never private data', async () => {
  const valid = ['e02a','C034','0028'];
  for (const value of [...valid,'42','52','0','-1','4.2','23','43','255','042','e02ag','g02a','e02a private','e02a\nprivate','']) {
    let n = 0, saved;
    const pc = { async getStats() { return new Map([
      ['private', {type:'codec', mimeType:'video/H264',
        sdpFmtpLine:`profile-level-id=42e01f;max-recv-level=${value};secret=private`}],
      ['v', {type:'inbound-rtp',kind:'video',codecId:'private',id:'private-track',timestamp:++n*1000}]
    ]); }};
    const monitor = observeReceiver(pc, {}, ()=>'Main', data=>{saved=data;}, new EventTarget());
    await monitor.sample();
    await monitor.sample();
    monitor.stop();
    assert.equal(saved.intervals[0].fmtp,'profile-level-id=42e01f'+
      (valid.includes(value) ? `;max-recv-level=${value}` : ''));
    assert.doesNotMatch(JSON.stringify(saved),/private|secret|codecId/);
  }
});
test('selected codec, decoded format and display deltas stay private and reset', async () => {
  let callback, saved, n = 0;
  const video = { requestVideoFrameCallback(fn) { callback = fn; return 1; }, cancelVideoFrameCallback() {} };
  const pc = { async getStats() {
    n++;
    return new Map([
      ['other', { type:'codec', mimeType:'video/VP8' }],
      ['private-codec', { type:'codec', mimeType:'video/H264',
        sdpFmtpLine:'profile-level-id=42e01f;packetization-mode=1;extra=private' }],
      ['v', { type:'inbound-rtp', kind:'video', id:'private-track', timestamp:n*1000,
        codecId:n<5?'private-codec':undefined, frameWidth:n<3?1920:960,
        frameHeight:n<3?1080:540, framesDecoded:n*30 }]
    ]);
  }};
  const monitor = observeReceiver(pc, video, ()=>'Main', x=>{saved=x;}, new EventTarget());
  await monitor.sample();
  const show = (presentedFrames,expectedDisplayTime) => callback(0,{presentedFrames,expectedDisplayTime});
  show(1,0); show(2,20); show(3,40); show(4,160);
  await monitor.sample();
  show(5,180);
  await monitor.sample();
  show(6,200); show(8,240);
  await monitor.sample();
  await monitor.sample();
  await monitor.sample();
  monitor.stop();
  assert.equal(saved.intervals.length,3);
  const [a,b,c] = saved.intervals;
  assert.deepEqual([a.codec,a.fmtp,a.width,a.height,a.decodedFps],
    ['video/H264','profile-level-id=42e01f;packetization-mode=1',1920,1080,30]);
  assert.deepEqual(a.presentation,{fps:18.75,count:3,p50Ms:20,p95Ms:120,p99Ms:120,pauses:1,incomplete:false});
  assert.equal(b.width,960);
  assert.equal(b.presentation.incomplete,true);
  assert.equal(b.presentation.p95Ms,null);
  assert.equal(c.codec,null);
  assert.equal(c.presentation,null);
  assert.doesNotMatch(JSON.stringify(saved),/private|codecId|ssrc|expectedDisplayTime/);
});
test('periodic failures persist only a count and split the samples', async t => {
  let tick, saved, n = 0;
  t.mock.method(globalThis, 'setInterval', fn => { tick = fn; return 0; });
  const pc = { async getStats() {
    n++;
    if (n === 3 || n === 4) throw new Error('private-message');
    return new Map([[1, { id: 'private-id', type: 'inbound-rtp', kind: 'video',
      timestamp: n * 1000, packetsLost: n }]]);
  } };
  const page = new EventTarget();
  page.defaultView = new EventTarget();
  observeReceiver(pc, {}, () => 'Light', data => { saved = data; }, page);
  for (let i = 0; i < 6; i++) await tick();
  page.defaultView.dispatchEvent(new Event('pagehide'));
  assert.equal(saved.sampleFailures, 2);
  assert.equal(saved.visibleMs, 2000);
  assert.deepEqual(saved.intervals.map(i => i.packetsLost), [1, 1]);
  assert.doesNotMatch(JSON.stringify(saved), /private/);
});
test('unknown generation, negative loss and resets do not establish zero loss', () => {
  assert.equal(summarizeReceiver([{ ...row, generation: undefined },
    { ...row, ms: 100, generation: undefined }]).intervals.length, 0);
  const result = summarizeReceiver([row, { ...row, ms: 100, packetsLost: -1 },
    { ...row, ms: 200, packetsLost: -1 }]);
  assert.deepEqual(result.intervals.map(i => i.packetsLost), [null, null]);
});
test('visibility, profile and reconnect delimit independent windows', () => {
  const hidden = [row, { ...row, ms: 100, visible: false }, { ...row, ms: 200, visible: false }];
  assert.equal(summarizeReceiver(hidden).visibleMs, 0);
  const result = summarizeReceiver([row, { ...row, ms: 100, packetsLost: 4 },
    { ...row, ms: 200, generation: 2 }, { ...row, ms: 300, generation: 2, profile: 'Light' },
    { ...row, ms: 400, generation: 2, profile: 'Light', packetsLost: undefined }]);
  assert.equal(result.visibleMs, 200);
  assert.deepEqual(result.intervals.map(i => i.packetsLost), [2, null]);
});

test('only aggregate counters survive reload; callback gaps differ from freezes', async () => {
  let callback, saved;
  const video = { requestVideoFrameCallback(fn) { callback = fn; return 1; }, cancelVideoFrameCallback() {} };
  let n = 0;
  const pc = { async getStats() { return new Map([[1, { type: 'inbound-rtp', kind: 'video',
    id: 'private', timestamp: ++n * 1000, framesDecoded: n * 30, freezeCount: 1 }]]); } };
  const observer = observeReceiver(pc, video, () => 'Main', data => { saved = data; }, new EventTarget());
  await observer.sample();
  callback(10); callback(110); callback(211);
  await observer.sample();
  observer.stop();
  const [interval] = saved.intervals;
  assert.equal(interval.framesDecoded, 30);
  assert.equal(interval.freezeCount, 0);
  assert.equal(interval.pauses, 1);
  assert.equal(JSON.stringify(saved).includes('private'), false);
});
test('audio jitter and concealment independent of video loss', async () => {
  let saved, n = 0;
  const pc = { async getStats() {
    n++;
    return [{ type:'inbound-rtp', kind:'video', id:'v', timestamp:n*1000, packetsLost:99*n },
      { type:'inbound-rtp', kind:'audio', id:'private', timestamp:n*1000,
        jitterBufferDelay:n === 1 ? 0 : n === 2 ? 1 : 4, jitterBufferEmittedCount:n*100, packetsLost:n,
        packetsDiscarded:n*2, concealedSamples:n*960, concealmentEvents:n,
        insertedSamplesForDeceleration:n*4, removedSamplesForAcceleration:n*5 }];
  }};
  const monitor = observeReceiver(pc, {}, () => 'Main', x => { saved=x; }, new EventTarget());
  await monitor.sample();
  await monitor.sample();
  await monitor.sample();
  monitor.stop();
  assert.deepEqual(saved.intervals.map(i => i.audio.bufferMs), [10, 30]);
  assert.equal(saved.intervals[0].audio.packetsDiscarded, 2);
  assert.equal(saved.intervals[0].audio.concealmentEvents, 1);
  assert.equal(saved.intervals[0].audio.insertedSamplesForDeceleration, 4);
  assert.equal(saved.intervals[0].audio.removedSamplesForAcceleration, 5);
  assert.equal(saved.intervals[0].audio.packetsLost, 1);
  assert.equal(saved.intervals[0].audio.concealedSamples, 960);
  assert.doesNotMatch(JSON.stringify(saved), /private/);
});
test('audio survives video profile, absence and replacement; reconnect and audio replacement reset it', async () => {
  let n = 0, saved;
  const samples = [];
  const losses = [1, 2, 3, 4, 5, 12, 14, 17];
  const pc = new EventTarget();
  pc.getStats = async () => {
    n++;
    const rows = [{ type: 'inbound-rtp', kind: 'audio', id: n < 6 ? 'private1' : 'private2',
      timestamp: n * 1000, packetsLost: losses[n - 1] }];
    if (n !== 3) rows.push({ type: 'inbound-rtp', kind: 'video', id: n < 4 ? 'v' : 'w', timestamp: n * 1000 });
    return rows;
  };
  const monitor = observeReceiver(pc, {}, () => n === 1 ? 'Main' : 'Light',
    data => { saved = data; }, new EventTarget(), row => samples.push(row));
  for (let i = 0; i < 7; i++) await monitor.sample();
  pc.dispatchEvent(new Event('connectionstatechange'));
  await monitor.sample();
  monitor.stop();
  const result = summarizeReceiver(samples.slice(0, 5));
  assert.equal(result.audioIntervals.length, 4);
  assert.deepEqual(saved.audioIntervals.map(i => i.packetsLost), [1, 1, 1, 1, 2]);
  assert.equal(saved.intervals.length, 3);
  assert.doesNotMatch(JSON.stringify(saved), /private/);
});
