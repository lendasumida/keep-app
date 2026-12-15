const known = x => typeof x === 'string' && x.trim() !== '' && x.trim().toUpperCase() !== 'ND'
const positive = x => Number.isSafeInteger(x) && x > 0
const inputs = {
  source:known,captureWidth:positive,captureHeight:positive,requestedFps:positive,
  receiver:known,receiverVersion:known,route:known,viewers:positive,capKbps:positive,
}

// Resumos já qualificados. Uma reprovação também é uma observação.
function complete(windows) {
  return Array.isArray(windows) && windows.length === 3 &&
    [0,1,2].every(i => ['aprovada','parcial','reprovada'].includes(windows[i]?.status))
}

export function compareRuns(a,b) {
  const differences = Object.keys(inputs).filter(key =>
    !inputs[key](a?.[key]) || a[key] !== b?.[key])
  if (!known(a?.version) || !known(b?.version)) differences.push('version')
  if (!complete(a?.windows) || !complete(b?.windows)) differences.push('windows')
  const comparable = differences.length === 0
  return {comparable,differences,reason:comparable ? null :
    `Condições divergentes ou dados incompletos: ${differences.join(', ')}`}
}
