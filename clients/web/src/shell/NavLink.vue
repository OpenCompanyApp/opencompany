<script setup lang="ts">
import { computed } from 'vue'
import { RouterLink, useRoute } from 'vue-router'
import Icon from '@/components/shared/Icon.vue'
import { legacyHref, navTarget, type NavItem } from './nav'

const props = defineProps<{ item: NavItem; slug: string; collapsed?: boolean }>()
const route = useRoute()
const active = computed(() => !!props.item.route
    && (route.meta.navId === props.item.id || route.matched.some(record => record.name === props.item.route)))
const link = computed(() => props.item.legacy_href !== undefined
    ? { href: legacyHref(props.slug, props.item.legacy_href) }
    : { to: navTarget(props.item, props.slug) })
</script>

<template>
  <component
    :is="item.legacy_href !== undefined ? 'a' : RouterLink"
    v-bind="link"
    :aria-label="collapsed ? item.label : undefined"
    :class="[
      'group flex items-center rounded-lg transition-colors duration-150 outline-none focus-visible:ring-1 focus-visible:ring-neutral-400',
      collapsed ? 'justify-center p-2' : 'gap-2.5 px-3 py-2',
      active ? 'bg-neutral-200 dark:bg-neutral-800 text-neutral-900 dark:text-white'
        : 'hover:bg-neutral-200 dark:hover:bg-neutral-800 text-neutral-600 dark:text-neutral-300',
    ]"
  >
    <Icon :name="active ? item.iconActive ?? item.icon : item.icon" class="w-[18px] h-[18px] shrink-0" />
    <span v-if="!collapsed" class="text-sm truncate flex-1">{{ item.label }}</span>
  </component>
</template>
