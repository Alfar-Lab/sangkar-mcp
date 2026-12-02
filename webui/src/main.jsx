import { Network } from 'lucide-preact';
import { render } from 'preact';
import 'tailwindcss/index.css';

render(
  <main class="min-h-screen bg-slate-950 px-6 py-10 text-slate-100">
    <header class="mx-auto flex max-w-4xl items-center gap-3">
      <Network aria-hidden="true" class="size-6 text-sky-300" />
      <h1 class="text-2xl font-semibold">Sangkar WebUI</h1>
    </header>
  </main>,
  document.getElementById('app'),
);
