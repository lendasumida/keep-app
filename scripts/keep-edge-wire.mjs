// Isolated libtest, one Host and two subscribers. Count actual candidate
// datagrams independently from video reservations or the proxy of viewer B.
export function hostTraffic(sample) {
  const { before, after, elapsedUs } = sample ?? {}
  if (!Number.isSafeInteger(elapsedUs) || elapsedUs <= 0) return null
  function delta(key) {
    const a = before?.[key], b = after?.[key]
    return Number.isSafeInteger(a) && Number.isSafeInteger(b) && a >= 0 && b >= a ? b - a : null
  }
  if (delta('unsupported') !== 0 || delta('sendErrors') !== 0) return null
  const elapsedMs = elapsedUs / 1000
  const out = { elapsedMs }
  for (const side of ['sent', 'received']) {
    const packets = delta(side + 'Packets')
    const bytes = delta(side + 'Bytes')
    const wire = delta(side + 'WireBytes')
    if (!packets || !bytes || !wire || packets > bytes) return null
    // Each direct UDP datagram contributes 28 (v4) or 48 (v6) bytes.
    const headers = wire - bytes
    if (headers < packets * 28 || headers > packets * 48 || (headers - packets * 28) % 20) return null
    out[side + 'Packets'] = packets
    out[side + 'Bytes'] = bytes
    out[side + 'WireBytes'] = wire
    out[side + 'WireKbps'] = wire * 8 / elapsedMs
  }
  return out
}
