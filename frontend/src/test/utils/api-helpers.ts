/** Assert an API response was successful and return the typed data; throws on error. */
export function expectApiSuccess<T>(response: { data?: T; error?: any }): T {
  if (response.error) {
    throw new Error(`API call failed: ${JSON.stringify(response.error)}`)
  }
  if (!response.data) {
    throw new Error('API response missing data field')
  }
  return response.data
}
