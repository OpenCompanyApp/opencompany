import vue from 'eslint-plugin-vue'
import tseslint from 'typescript-eslint'

export default [
    { ignores: ['src/api/schema.d.ts'] },
    ...vue.configs['flat/essential'],
    { files: ['**/*.ts'], languageOptions: { parser: tseslint.parser } },
    {
        files: ['**/*.vue'],
        languageOptions: { parserOptions: { parser: tseslint.parser } },
        rules: { 'vue/multi-word-component-names': 'off' },
    },
]
