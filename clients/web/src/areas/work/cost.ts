const currency = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 4 })
const smallest = 0.0001

/** Show an unknown cost as a dash, and never round a real cost down to $0.00. */
export function formatCost(cost: number | null | undefined) {
  if (cost == null) return '—'
  if (cost > 0 && cost < smallest) return `<${currency.format(smallest)}`
  return currency.format(cost)
}
