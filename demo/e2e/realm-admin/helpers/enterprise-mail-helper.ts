import { once } from 'node:events'
import { createServer } from 'node:http'
import { expect, type APIRequestContext } from '@playwright/test'
import { BASE_URL } from '../../helpers/environment-setup'

// Exercise the actual delivery and verification path, keeping test mail on loopback.
export async function withMailbox(
  api: APIRequestContext,
  email: string,
  verify: (readCode: () => string) => Promise<void>,
) {
  const base = BASE_URL + '/api/configs'
  const [existing, status] = await Promise.all([
    api.get(base + '/email/base_url'),
    api.get(base + '/email/status'),
  ])
  expect(existing.status(), 'Do not replace an existing delivery override').toBe(404)
  expect(status.ok()).toBe(true)
  const configured = (await status.json()).configured
  let code = ''
  let failDelivery = true
  const server = createServer(async (req, res) => {
    if (req.method !== 'POST' || req.url !== '/emails') return res.writeHead(404).end()
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    const mail = JSON.parse(Buffer.concat(chunks).toString())
    if (mail.to.length !== 1 || mail.to[0] !== email) return res.writeHead(400).end()
    if (failDelivery) {
      failDelivery = false
      return res.writeHead(503).end()
    }
    code = mail.text.match(/\b\d{6}\b/)?.[0] ?? ''
    res.writeHead(200, { 'content-type': 'application/json' }).end('{"id":"demo"}')
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  try {
    const address = server.address()
    if (!address || typeof address === 'string') throw new Error('Missing mailbox port')
    const values: Record<string, string> = { base_url: 'http://127.0.0.1:' + address.port }
    if (!configured)
      Object.assign(values, {
        provider: 'resend',
        from_address: 'demo@example.test',
        resend_api_key: 're_demo_setup_key',
      })
    const response = await api.post(base + '/batch', {
      data: {
        configs: Object.entries(values).map(([configKey, configValue]) => ({
          configType: 'email',
          configKey,
          configValue,
          isSecret: configKey === 'resend_api_key',
          enabled: true,
        })),
      },
    })
    expect(response.ok()).toBe(true)
    try {
      await verify(() => code)
    } finally {
      const deletions = await Promise.all(
        Object.keys(values).map((key) => api.delete(base + '/email/' + key)),
      )
      for (const deletion of deletions) expect(deletion.ok()).toBe(true)
    }
  } finally {
    server.close()
    server.closeAllConnections()
  }
}
