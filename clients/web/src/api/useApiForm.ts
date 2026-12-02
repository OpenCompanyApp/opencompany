import { reactive, ref } from 'vue'
import { ApiError } from './errors'

/** Run one submission at a time and retain server validation messages for the form. */
export function useApiForm<T extends object>(initial: T) {
    const values = reactive({ ...initial }) as T
    const errors = reactive<Record<string, string>>({})
    const message = ref('')
    const processing = ref(false)

    async function submit(action: (body: T) => Promise<void>) {
        if (processing.value) return
        processing.value = true
        message.value = ''
        Object.keys(errors).forEach(field => delete errors[field])
        try {
            await action({ ...values })
        } catch (error) {
            if (error instanceof ApiError) {
                if (error.status === 422) {
                    for (const [field, messages] of Object.entries(error.errors)) {
                        if (messages[0]) errors[field] = messages[0]
                    }
                }
                if (!Object.keys(errors).length) message.value = error.message
            } else {
                message.value = 'Something went wrong. Please try again.'
            }
        } finally {
            processing.value = false
        }
    }

    function reset(...keys: (keyof T)[]) {
        for (const key of keys) values[key] = initial[key]
    }

    return { values, errors, message, processing, submit, reset }
}
