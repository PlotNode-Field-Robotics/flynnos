import { mount } from 'svelte';
import './styles/tokens.css';
import './styles/themes.css';
import './styles/base.css';
import App from './App.svelte';
import { startAppearance } from './lib/appearance.svelte';

const target = document.getElementById('app');
if (!target) throw new Error('#app is missing from index.html');

startAppearance();

export default mount(App, { target });
