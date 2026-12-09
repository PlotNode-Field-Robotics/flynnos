import js from '@eslint/js';
import globals from 'globals';
import svelte from 'eslint-plugin-svelte';
import ts from 'typescript-eslint';

export default ts.config(
  { ignores: ['dist/', 'node_modules/', 'playwright-report/', 'test-results/', 'e2e-report/'] },
  js.configs.recommended,
  ...ts.configs.recommended,
  ...svelte.configs.recommended,
  {
    languageOptions: { globals: { ...globals.browser, __BUILD_ID__: 'readonly' } },
  },
  {
    files: ['**/*.svelte', '**/*.svelte.ts'],
    languageOptions: { parserOptions: { parser: ts.parser } },
  },
  {
    // build, test and server scripts run in Node
    files: ['scripts/**', 'e2e/**', 'playwright.config.ts', 'vite.config.ts', 'eslint.config.js'],
    languageOptions: { globals: { ...globals.node } },
  },
  {
    // the service worker runs in a worker scope
    files: ['sw/**'],
    languageOptions: { globals: { ...globals.serviceworker } },
  },
  {
    // The anti-skip rule (RL-43): a skipped or focused test is a failure.
    files: ['e2e/**'],
    rules: {
      'no-restricted-properties': [
        'error',
        { object: 'test', property: 'skip', message: 'Do not skip tests (RL-43).' },
        { object: 'test', property: 'only', message: 'Do not focus tests (RL-43).' },
        { object: 'test', property: 'fixme', message: 'Do not park tests (RL-43).' },
        { object: 'test', property: 'fail', message: 'Do not invert tests (RL-43).' },
      ],
    },
  },
  {
    rules: {
      'svelte/no-at-html-tags': 'error',
    },
  },
);
