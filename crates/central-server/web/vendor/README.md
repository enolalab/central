# Third-party markdown library licenses

`marked` and `dompurify` are now bundled by Vite from `web/package.json` into
`crates/central-server/web/dist/assets/app.js` (they are no longer served from
`/app/vendor/`). CSP stays `script-src 'self'; style-src 'self'` with no
external resource loaded at runtime.

The license files below are retained for attribution:

| File | Library | License |
|---|---|---|
| `LICENSE-marked` | marked | MIT |
| `LICENSE-dompurify` | DOMPurify | Apache-2.0 / MPL-2.0 |

## SHA-256

```
8e3a3f82f59a60958f56ca08f445647c32a4733dc7ca6c2c46f6eb898471ab9c  LICENSE-marked
cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30  LICENSE-dompurify
```

Verify with: `sha256sum LICENSE-marked LICENSE-dompurify`
