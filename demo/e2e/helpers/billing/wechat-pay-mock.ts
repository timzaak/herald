// Local WeChat Pay v3 mock so the unified-order flow runs without api.mch.weixin.qq.com (no merchant qualification).
// Reachable because the demo backend runs on the host; the seeded realm_config base_url points here.
// Signatures are accepted WITHOUT verification — demos assert outbound order bodies; inbound webhook crypto is real
// (wechat-webhook-simulation.ts).

import { createServer, type IncomingMessage, type Server } from 'node:http'
import { randomUUID } from 'crypto'

export interface RecordedNativeOrder {
  outTradeNo: string
  appid: string
  mchid: string
  description: string
  amountTotal: number
  currency: string
  timeExpire: string
  notifyUrl: string
}

export interface RecordedJsapiOrder extends RecordedNativeOrder {
  payerOpenid: string
}

export interface WechatPayMock {
  url: string
  port: number
  nativeOrders: RecordedNativeOrder[]
  jsapiOrders: RecordedJsapiOrder[]
  close(): Promise<void>
}

interface OrderRequestBody {
  appid?: string
  mchid?: string
  description?: string
  out_trade_no?: string
  time_expire?: string
  notify_url?: string
  amount?: { total?: number; currency?: string }
  payer?: { openid?: string }
}

function readBody(req: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = []
    req.on('data', (chunk: Buffer) => chunks.push(chunk))
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')))
    req.on('error', reject)
  })
}

function toNativeOrder(body: OrderRequestBody): RecordedNativeOrder {
  if (!body.out_trade_no) {
    throw new Error('wechat-pay-mock: order body missing out_trade_no')
  }
  return {
    outTradeNo: body.out_trade_no,
    appid: body.appid ?? '',
    mchid: body.mchid ?? '',
    description: body.description ?? '',
    amountTotal: body.amount?.total ?? 0,
    currency: body.amount?.currency ?? '',
    timeExpire: body.time_expire ?? '',
    notifyUrl: body.notify_url ?? '',
  }
}

export async function startWechatPayMock(): Promise<WechatPayMock> {
  const nativeOrders: RecordedNativeOrder[] = []
  const jsapiOrders: RecordedJsapiOrder[] = []

  const server: Server = createServer((req, res) => {
    void (async () => {
      const url = req.url ?? ''
      if (req.method === 'POST' && url === '/v3/pay/transactions/native') {
        const order = toNativeOrder(JSON.parse(await readBody(req)) as OrderRequestBody)
        nativeOrders.push(order)
        res.writeHead(200, { 'Content-Type': 'application/json' })
        res.end(JSON.stringify({ code_url: `weixin://wxpay/demo/${randomUUID()}` }))
        return
      }
      if (req.method === 'POST' && url === '/v3/pay/transactions/jsapi') {
        const body = JSON.parse(await readBody(req)) as OrderRequestBody
        const order: RecordedJsapiOrder = {
          ...toNativeOrder(body),
          payerOpenid: body.payer?.openid ?? '',
        }
        jsapiOrders.push(order)
        res.writeHead(200, { 'Content-Type': 'application/json' })
        res.end(JSON.stringify({ prepay_id: `demo_prepay_${randomUUID()}` }))
        return
      }
      res.writeHead(404, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ code: 'NOT_FOUND', message: `no mock route for ${req.method} ${url}` }))
    })().catch((err: unknown) => {
      res.writeHead(500, { 'Content-Type': 'application/json' })
      res.end(JSON.stringify({ code: 'MOCK_ERROR', message: String(err) }))
    })
  })

  await new Promise<void>((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => resolve())
  })

  const address = server.address()
  if (address === null || typeof address === 'string') {
    server.close()
    throw new Error(`wechat-pay-mock: unexpected listen address ${String(address)}`)
  }

  return {
    url: `http://127.0.0.1:${address.port}`,
    port: address.port,
    nativeOrders,
    jsapiOrders,
    close: () =>
      new Promise<void>((resolve, reject) => {
        server.close((err) => (err ? reject(err) : resolve()))
      }),
  }
}
