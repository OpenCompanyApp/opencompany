import { computed } from 'vue'
import { useRoute } from 'vue-router'
import { useSession } from './runtime'

/** History URLs use slugs. API resources and realtime subscriptions use membership IDs. */
export function useCurrentWorkspace() {
    const route = useRoute()
    const { data: session } = useSession()
    const memberships = computed(() => session.value?.memberships ?? [])
    const membership = computed(() => memberships.value.find(item => item.workspace.slug === route.params.ws))
    const workspace = computed(() => membership.value?.workspace)
    const role = computed(() => membership.value?.role)

    return {
        workspace,
        workspaces: computed(() => memberships.value.map(item => item.workspace)),
        id: computed(() => workspace.value?.id),
        role,
        isAdmin: computed(() => role.value === 'owner' || role.value === 'admin'),
    }
}
