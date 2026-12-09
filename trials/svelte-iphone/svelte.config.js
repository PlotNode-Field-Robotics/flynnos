import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

export default {
  preprocess: vitePreprocess(),
  compilerOptions: {
    // Runes mode for the whole project: legacy syntax is a compile error.
    runes: true,
  },
};
