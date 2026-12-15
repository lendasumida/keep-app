import assert from 'node:assert/strict'
import test from 'node:test'
import { hostTraffic } from './keep-edge-wire.mjs'

const before = {
  sentPackets: 20, sentBytes: 10000, sentWireBytes: 10560,
  receivedPackets: 10, receivedBytes: 2000, receivedWireBytes: 2280,
  unsupported: 0, sendErrors: 0,
}
const after = {
  sentPackets: 1020, sentBytes: 510000, sentWireBytes: 548560,
  receivedPackets: 110, receivedBytes: 12000, receivedWireBytes: 15080,
  unsupported: 0, sendErrors: 0,
}
const sample = { before, after, elapsedUs: 1_000_000 }

test('host accounts for both directions and mixed IPv4/IPv6 headers separately', () => {
  assert.deepEqual(hostTraffic(sample), {
    elapsedMs: 1000, sentPackets: 1000, sentBytes: 500000, sentWireBytes: 538000,
    receivedPackets: 100, receivedBytes: 10000, receivedWireBytes: 12800,
    sentWireKbps: 4304, receivedWireKbps: 102.4,
  })
})

test('partial, reset, inconsistent or unsupported observations are not zero rates', () => {
  for (const r of [null, {}, { ...sample, elapsedUs: 0 }, { ...sample, elapsedUs: Infinity },
    { ...sample, before: undefined }, { ...sample, after: null }]) {
    assert.equal(hostTraffic(r), null)
  }
  for (const bad of [
    { unsupported: 1 }, { sendErrors: 1 }, { sentPackets: 19 }, { receivedBytes: 1999 },
    { receivedPackets: 10 }, { sentWireBytes: 548559 }, { receivedWireBytes: 15060 },
    { receivedWireBytes: 17100 }, { sentBytes: NaN }, { sentBytes: 1.5 }, { sentWireBytes: null },
    { receivedBytes: 2000 }, { sentPackets: undefined },
  ]) {
    assert.equal(hostTraffic({ ...sample, after: { ...after, ...bad } }), null)
  }
  assert.equal(hostTraffic({ before, after: before, elapsedUs: 100000 }), null)
})
