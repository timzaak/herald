// Due date must stay on/after issue_date (validated at issue time, issue_date = run day), so it can
// never be hardcoded; today+30d in UTC YYYY-MM-DD matches the backend's date handling.
export function futureDueDate(): string {
  const d = new Date()
  d.setDate(d.getDate() + 30)
  return d.toISOString().slice(0, 10)
}
