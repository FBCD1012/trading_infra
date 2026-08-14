# BTC Ten-Minute Model Report Redesign Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Rebuild the BTC ten-minute model comparison PDF with readable model cards, a richer evidence set, and strict frozen-OOS sample separation.

**Architecture:** Keep the existing ReportLab generator as the static PDF surface. Add a small, deterministic analytics layer that loads the frozen cutoff from the artifact, derives per-event diagnostics from the CSV, and feeds full-width Matplotlib charts. Replace the crowded model-position section with one model per page and preserve the existing summary, protocol, recommendations, and appendix semantics.

**Tech Stack:** Python 3, ReportLab, Matplotlib, CSV/JSON, Poppler, pypdf.

---

### Task 1: Extend frozen-event analytics

**Files:**
- Modify: `/Users/dongqing/trading_system/tmp/pdfs/build_btc_ten_minute_model_report.py`

**Step 1: Add deterministic derived datasets**

Implement helpers for frozen-cutoff event loading, probability bins, confidence bands, per-event Brier values, session/volatility slices, model-pair joins, and model disagreement. Use the artifact `snapshot.generatedAt` as the cutoff and keep post-cutoff rows out of formal metrics.

**Step 2: Validate the derived counts**

Run the report module's data helpers and verify model counts are 125, 125, and 122 for M2-Z, M2-Z+momentum, and M3-distance. Verify session counts and volatility counts match the existing snapshot tables.

**Step 3: Commit**

```bash
git add tmp/pdfs/build_btc_ten_minute_model_report.py
git commit -m "feat: add frozen event diagnostics for model report"
```

### Task 2: Add richer evidence charts

**Files:**
- Modify: `/Users/dongqing/trading_system/tmp/pdfs/build_btc_ten_minute_model_report.py`

**Step 1: Add the chart functions**

Add full-width charts for probability distributions, confidence-band error rate, per-event Brier boxplots, volatility AUC, probability disagreement scatter, and M3-minus-M2 difference distribution. Keep existing stage AUC, future Brier, calibration, session AUC, cumulative AUC, and rolling Brier charts.

**Step 2: Add chart contracts in code comments/metadata**

For every chart define the question, takeaway, sample size, and caveat in the adjacent report paragraph. Keep colors consistent: M2-Z blue, M2-Z+momentum gold, M3-distance olive; use markers/linestyles in addition to color where possible.

**Step 3: Render chart PNGs and inspect them**

Run the report generator and use `view_image` on each new chart. Fix clipping, label overlap, unreadable legends, and misleading axis limits before continuing.

### Task 3: Rebuild the narrative layout

**Files:**
- Modify: `/Users/dongqing/trading_system/tmp/pdfs/build_btc_ten_minute_model_report.py`

**Step 1: Split the model positioning section**

Create three separate pages, one per model. Each page has a compact metric strip, short advantage/shortcoming paragraphs, current role, and one supporting chart or table. Avoid long callout paragraphs that force dense wrapping.

**Step 2: Add richer analysis sections**

Add sections for probability quality, confidence risk, stability by session/volatility, and model disagreement. Pair every visual with an adjacent explanation that states how to read it, what it shows, and the sample-size limitation.

**Step 3: Label frozen vs new samples**

Add a visible note that new rows after the frozen timestamp are monitored separately and do not change formal OOS metrics.

### Task 4: Regression render and content verification

**Files:**
- Output: `/Users/dongqing/trading_system/output/pdf/BTC十分钟概率模型对比报告_2026-08-14.pdf`
- QA renders: `/Users/dongqing/trading_system/tmp/pdfs/`

**Step 1: Generate the PDF**

```bash
env PYTHONPATH=/private/tmp/codex-model-report-deps MPLCONFIGDIR=/private/tmp/codex-mpl-model-report \
  /Users/dongqing/.cache/codex-runtimes/codex-primary-runtime/dependencies/python/bin/python3 \
  /Users/dongqing/trading_system/tmp/pdfs/build_btc_ten_minute_model_report.py
```

Expected: exit 0 and a PDF under `output/pdf/`.

**Step 2: Render every page**

```bash
/Users/dongqing/.cache/codex-runtimes/codex-primary-runtime/dependencies/bin/override/pdftoppm \
  -png -r 90 output/pdf/BTC十分钟概率模型对比报告_2026-08-14.pdf tmp/pdfs/btc-model-report-final
```

Expected: one A4 PNG per PDF page with no blank pages or clipped content.

**Step 3: Verify text and structure**

Use bundled `pypdf` to check page count, key headings, frozen sample counts, `actionable=false`, and the frozen/new-sample note. Use `pdfinfo` to confirm A4 output.

**Step 4: Commit the generator change**

```bash
git add tmp/pdfs/build_btc_ten_minute_model_report.py
git commit -m "feat: redesign BTC model comparison report"
```
