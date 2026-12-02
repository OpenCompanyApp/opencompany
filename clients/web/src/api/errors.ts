export type FieldErrors = Record<string, string[]>

/** One failure shape for API errors and request failures without a response. */
export class ApiError extends Error {
    constructor(
        message: string,
        readonly code: string,
        readonly status: number,
        readonly errors: FieldErrors = {},
        readonly next?: string | null,
        readonly traceRef?: string | null,
    ) {
        super(message)
        this.name = 'ApiError'
    }

    static async from(response: Response): Promise<ApiError> {
        const body: unknown = await response.json().catch(() => undefined)
        const envelope = body && typeof body === 'object' ? body as Record<string, unknown> : {}
        const errors = envelope.errors
        const fields = errors && typeof errors === 'object'
            ? Object.fromEntries(Object.entries(errors).filter(
                ([, value]) => Array.isArray(value) && value.every(item => typeof item === 'string'),
            )) as FieldErrors
            : {}

        return new ApiError(
            typeof envelope.message === 'string' ? envelope.message : response.statusText || 'Request failed',
            typeof envelope.code === 'string' ? envelope.code : `http_${response.status}`,
            response.status,
            fields,
            typeof envelope.next === 'string' ? envelope.next : null,
            typeof envelope.trace_ref === 'string' ? envelope.trace_ref : null,
        )
    }
}

/** Linked objects use the same empty state for missing or inaccessible IDs. */
export function isUnavailableResource(error: unknown): boolean {
    return error instanceof ApiError && (error.status === 404 || error.status === 403)
}
