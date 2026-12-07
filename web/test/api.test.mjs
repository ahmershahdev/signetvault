import assert from 'node:assert/strict'
import { test } from 'node:test'
import { request } from '../src/api.ts'

test('sends coordinator mutations as JSON', async (context) => {
  const fetch = context.mock.method(globalThis, 'fetch', async () => {
    return Response.json({ address: 'receive-address' })
  })
  const response = await request('receive', {})
  assert.deepEqual(response, { address: 'receive-address' })
  assert.deepEqual(fetch.mock.calls[0].arguments, ['/api/receive', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: '{}',
  }])
})

test('surfaces errors from the API and request parser', async (context) => {
  const fetch = context.mock.method(globalThis, 'fetch', async () => {
    return Response.json({ error: 'Two signatures are required' }, { status: 422 })
  })
  fetch.mock.mockImplementationOnce(async () => new Response('Invalid request body', { status: 400 }))
  await assert.rejects(request('review', {}), /Invalid request body/)
  await assert.rejects(request('finalize', {}), /Two signatures are required/)
})
