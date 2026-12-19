# Select similar and check a total

Windows preview · local processing · one frozen display at a time

## Try it in a minute

Quit any other copy of Screen to Search from the tray. Run the preview and open **Order.png** from the practice folder. Hold Caps Lock or choose **Open Screen to Search** from the tray. Use Smart mode and let scanning finish. If your selections copy and close immediately, turn off **Quick-copy on release** in Settings.

1. Click **$13.77** and choose **Check total**. The app highlights the subtotal and tax. The two amounts add up to the clicked price.
2. Choose **Use items**. The sandwich and coffee replace the subtotal. Exclude the coffee by clicking **$4.25**. The comparison now shows **$4.25 short**. Click it again to restore it.
3. Choose **Copy math** to paste the equation and comparison in a message. No browser, spreadsheet or account is required.

![The receipt with the sandwich, coffee and tax selected. Their sum matches the clicked total.](media/check-total.png)

Open **Invoices.png** for a second example. Click **INV-104** and choose **Select similar**, then **Copy list**. Paste into a blank column. The result contains the three invoice IDs in screen order and leaves out the purchase order. Capture again and check **$19.01**. Both $7.25 charges count, the estimates stay out, and the three charges add up to $19.00.

![The charged column is one cent short, with the estimate column and later purchase order excluded.](media/check-invoices.png)

## Keyboard controls

| When | Keys | Action |
| --- | --- | --- |
| After selecting one word or price | M | Review similar values |
| After selecting a price | Shift+T | Check that price against the column above it |
| During review | Arrows or Tab / Shift+Tab | Move through matches and inspect the recognized text |
| During review | Space | Include or exclude the focused match |
| During list review | C | Switch between the original column and all columns when available |
| During review | T | Start or end a total check when available |
| During a check | B | Switch between equivalent item and subtotal views when available |
| During review | Ctrl+C | Copy included values, one per line |
| During review | Ctrl+Shift+C | Copy the sum, or the equation during a check |
| During review | Esc or right-click | Return to the original selection |

## What the app infers

**Select similar** recognizes currency markers, percentages, numbers, email addresses, codes with the same letter prefix and numeric suffix, and repeated words ignoring case. It can join nearby fragments on one OCR line. It preserves duplicate rows because two identical charges can both matter. **This column** uses the left or right edges of the clicked example. List mode adds all selected prices, including any total rows, so use **Check total** for a receipt.

**Check total** considers recognized prices with the same currency marker in the same column above the example. It looks for the shortest consecutive run ending immediately above the example whose sum matches it, with at least two terms. If the first price in that run has its own matching run, the two views are interchangeable. If the total disagrees, the app starts at the last apparent subtotal with a subsequent charge, or includes all eligible rows if none is found. Click rows to correct the interpretation.

The calculation uses integer hundredths. A single separator followed by three digits, conflicting decimal conventions or an overflow can disable a sum. A shared symbol such as $ cannot distinguish national currencies. Prices without currency markers are treated as numbers for list selection. The app does not infer missing signs, taxes or units. A match only describes the selected OCR values. A wrong digit, missing row, unrelated amount or coincidental subtotal can still give a plausible result. Compare every highlighted amount with the original before relying on it.

Review runs locally on existing OCR results. Only the requested output is copied. The usual clipboard and optional in-memory app history apply.

## Why this interaction

[Google's multi-object Circle to Search](https://blog.google/products-and-platforms/products/search/circle-to-search-february-2026/) explores multiple objects in a picture. [Microsoft Click to Do](https://support.microsoft.com/en-gb/windows/ai/ai-features/click-to-do-do-more-with-what-s-on-your-screen) offers contextual actions on visible content. [Text Grab](https://textgrab.net/docs/use-cases.html) already suggests text patterns from one example. [LAPIS](https://www.cs.cmu.edu/~rcm/papers/chi02/chi02.html) and [FlashExtract](https://www.microsoft.com/en-us/research/publication/flashextract-framework-data-extraction-examples/) describe earlier research on selection and extraction by example.

The design question here is whether a person can inspect **why** a number adds up without leaving the original screen. A generic [subset-sum finder](https://sumpanda.com/subset-sum-reconciliation-finder/) can produce chance matches. Reading upward within one column limits the combinations, and switching between two equivalent sets of highlighted rows exposes possible double counting. The current method relies on geometry and arithmetic. It does not read the meaning of a label like “tax” or “subtotal.”

## Controlled experiment

The Windows test renders synthetic screens with GDI, runs the bundled PP-OCRv6 model, simulates a click at the expected coordinates, and checks the overlay output. It uses no personal data.

| Task | Observed result on the development machine |
| --- | --- |
| Recover five prices in order and exclude a neighboring order | 12 of 12 renderings |
| Produce subtotal plus tax, then expand to two items plus tax | 12 of 12 renderings |
| Extract three invoice IDs and ignore a different prefix | Passed on the separate invoice layout |
| Catch a one-cent difference despite two equal charges and a second column | Passed on the separate invoice layout |

The receipt uses Segoe UI and Arial at 16, 22 and 30 pixels on light and dark backgrounds. These are repeated renderings of **one** receipt. The second layout uses Consolas at 22 pixels. Summing every price above $13.77 gives $26.52 because it includes both the items and their subtotal. Substitution removes the $12.75 duplication. This regression test leaves accuracy on real bills and user preferences unmeasured.

To reproduce on Windows with the repository models and the ONNX Runtime DLL in `rust/target/release`, run these commands from `rust`.

```powershell
cargo test --workspace
cargo test -p sts-win review_receipt_ocr -- --ignored --nocapture
```

The second command writes the two practice images and two GDI overlay previews to `rust/target`.

## What to test next

1. **Find silent mistakes first.** Collect consented, redacted examples with coupons, tips, misaligned columns, mixed currencies and missing symbols. Compare simple column addition, the current rule and manual selection on unseen layouts. Count misleading matches separately from cases where no result is offered.
2. **Measure useful effort.** Give occasional users and spreadsheet users the same tasks in alternating order with normal copy and with review. Record correct pastes, time to first correct paste, corrections and whether people notice a deliberately wrong total. A faster wrong paste counts as failure.
3. **Try a second example.** Let a person point to an invoice ID and a corresponding charge, then preview the paired columns before pasting. Leave ambiguous rows blank and mark them for inspection. Test on missing cells and wrapped lines before adding reusable rules.

