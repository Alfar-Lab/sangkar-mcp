import assert from 'node:assert/strict';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';

const DEV_HOST = '127.0.0.1';
const API_PATH = /^\/webui\/api(?:[/?]|$)/;

function viteUrl(req) {
  return new URL(`http://${DEV_HOST}:${req.socket.localPort}`);
}

function devConfig() {
  const value = process.env.SANGKAR_WEBUI_TARGET ?? 'http://127.0.0.1:7317';
  const target = URL.parse(value);
  // Numeric loopback only: a hostname must not turn this into a remote proxy.
  assert(
    target && ['http:', 'https:'].includes(target.protocol) &&
      (/^127(?:\.\d{1,3}){3}$/.test(target.hostname) || target.hostname === '[::1]') &&
      target.href === `${target.origin}/`,
    'SANGKAR_WEBUI_TARGET must be a loopback HTTP(S) origin with no credentials, path, query, or fragment',
  );

  return {
    plugins: [{
      name: 'sangkar-loopback',
      configResolved(config) {
        assert.equal(config.server.host, DEV_HOST, `Vite must bind to ${DEV_HOST}`);
      },
      configureServer(server) {
        server.middlewares.use((req, res, next) => {
          const vite = viteUrl(req);
          if (req.headers.host !== vite.host) {
            return res.writeHead(403).end('Forbidden Host');
          }
          // A backend-origin POST would look trusted upstream even without a rewrite.
          if (req.method === 'POST' && API_PATH.test(req.url) && req.headers.origin !== vite.origin) {
            return res.writeHead(403).end('Forbidden Origin');
          }
          next();
        });
      },
    }],
    server: {
      host: DEV_HOST,
      cors: false,
      proxy: {
        [API_PATH.source]: {
          target: target.origin,
          changeOrigin: true,
          followRedirects: false,
          configure(proxy) {
            proxy.on('proxyReq', (proxyReq, req) => {
              if (req.method === 'POST' && req.headers.origin === viteUrl(req).origin) {
                proxyReq.setHeader('Origin', target.origin);
              }
            });
          },
        },
      },
    },
  };
}

export default defineConfig(({ command, isPreview }) => {
  const dev = command === 'serve' && !isPreview ? devConfig() : {};
  return {
    base: '/',
    esbuild: { jsx: 'automatic', jsxImportSource: 'preact' },
    ...dev,
    plugins: [tailwindcss(), ...(dev.plugins ?? [])],
  };
});
