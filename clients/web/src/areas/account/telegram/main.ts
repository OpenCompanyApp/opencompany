import '@/styles/app.css'
import '@fontsource-variable/lexend'
import { createApp } from 'vue'
import { QueryClient, VueQueryPlugin } from '@tanstack/vue-query'
import MiniApp from './MiniApp.vue'

createApp(MiniApp)
  .use(VueQueryPlugin, { queryClient: new QueryClient() })
  .mount('#app')
