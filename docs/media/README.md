# README media credits & regeneration

## Image credits

The Wikipedia-based demos (`illustrated-walkthrough.gif`, `screen-to-search-demo.mp4`, `demo-smart-text.gif`, and `demo-lasso-image.gif`) use a cropped screenshot of [“Pillars of Creation”](https://en.wikipedia.org/w/index.php?title=Pillars_of_Creation&oldid=1381725509) by Wikipedia contributors. Wikipedia's article text is available under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The screenshot was cropped and combined with reconstructed interface elements and captions; the Wikipedia-derived portions of `wikipedia-reference.png`, `illustrated-walkthrough.gif`, `screen-to-search-demo.mp4`, `demo-smart-text.gif`, and `demo-lasso-image.gif` are distributed under CC BY-SA 4.0.

The 1995 Hubble photograph shown in the article is credited to [NASA/ESA, Jeff Hester and Paul Scowen (Arizona State University)](https://esahubble.org/images/opo9544a/).

`demo-qr-code.gif` and `settings-preview.png` are original illustrated reconstructions of the Screen to Search v0.8 native Windows interface (`rust/crates/sts-win/src/overlay.rs` and `settings_ui.rs`).

## Regenerating the demos

All animated demos and the Settings UI preview are generated programmatically from [`tools/generate_readme_demo.py`](../../tools/generate_readme_demo.py) (reconstructions of the native UI rather than screen recordings).

Install Pillow and FFmpeg (including `libx264`), then run from the repository root:

```sh
python tools/generate_readme_demo.py
```

Useful options:

- `--preview` — renders a multi-frame contact sheet to your temp directory without encoding video/GIFs.
- `--only {main,smart,lasso,qr,settings}` — regenerates a single asset.
