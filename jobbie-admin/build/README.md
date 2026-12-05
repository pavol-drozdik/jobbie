# JOBBIE Admin build assets

| File | Purpose |
|------|---------|
| `icon.svg` | Source artwork (JOBBIE greens + shield + “JA”) |
| `icon-1024.png` | Master raster (regenerate with script) |
| `icon.ico` | Windows (copied to `src-tauri/icons/`) |
| `icon.icns` | macOS (copied to `src-tauri/icons/`) |
| `api.env`, `github-update-token` | Written by CI (`npm run env:packaged`, `npm run update:token`); bundled as Tauri resources; git-ignored |

Regenerate after editing the SVG:

```bash
cd jobbie-admin
npm run icons:generate
```

On macOS you can alternatively run `iconutil -c icns build/icon.iconset` if you maintain an `.iconset` folder; the repo ships committed `.ico` / `.icns` so friends and CI do not need ImageMagick.
