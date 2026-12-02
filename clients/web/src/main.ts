import '@/styles/app.css'
import '@fontsource-variable/lexend'
import 'highlight.js/styles/github-dark.css'
import '@/composables/useColorMode'

import { createApp } from 'vue'
import { VueQueryPlugin } from '@tanstack/vue-query'
import App from './App.vue'
import { createAppRouter } from './router'
import { createRuntime, RuntimeKey } from './session/runtime'

async function start() {
    const runtime = createRuntime()
    const router = await createAppRouter(runtime)
    createApp(App)
        .provide(RuntimeKey, runtime)
        .use(VueQueryPlugin, { queryClient: runtime.queries })
        .use(router)
        .mount('#app')
}

void start().catch(() => {
    const root = document.querySelector('#app')
    if (!root) return
    const error = document.createElement('p')
    error.setAttribute('role', 'alert')
    error.className = 'mx-auto my-12 max-w-sm text-center text-sm text-neutral-900 dark:text-white'
    error.textContent = 'Could not load OpenCompany. Reload to try again.'
    root.append(error)
})
