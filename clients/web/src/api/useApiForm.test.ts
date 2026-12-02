import { expect, it, vi } from 'vitest'
import { ApiError } from './errors'
import { useApiForm } from './useApiForm'

it('retains the first 422 message for each field and clears it on a retry', async () => {
    const form = useApiForm({ email: '' })
    await form.submit(async () => { throw new ApiError('Invalid', 'validation_failed', 422, { email: ['Required', 'Invalid'] }) })
    expect(form.errors.email).toBe('Required')
    form.values.email = 'owner@example.test'
    const submit = vi.fn(async () => {})
    await form.submit(submit)
    expect(submit).toHaveBeenCalledWith({ email: 'owner@example.test' })
    expect(form.errors).toEqual({})
})

it('locks concurrent submissions and surfaces a general API error', async () => {
    const form = useApiForm({})
    let reject!: (error: Error) => void
    const submit = vi.fn(() => new Promise<void>((_, fail) => { reject = fail }))
    const pending = form.submit(submit)
    expect(form.processing.value).toBe(true)
    await form.submit(submit)
    reject(new ApiError('Try again later', 'rate_limited', 429))
    await pending
    expect(submit).toHaveBeenCalledTimes(1)
    expect(form.processing.value).toBe(false)
    expect(form.message.value).toBe('Try again later')
})
