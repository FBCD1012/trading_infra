# FBCD README Logo Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a heavy, italic FBCD vector wordmark to the GitHub README with automatic light/dark theme selection.

**Architecture:** Two SVG assets share identical path geometry and differ only in theme colors. The README selects the correct asset through a `<picture>` element; the primary wordmark uses paths so rendering does not depend on installed fonts.

**Tech Stack:** SVG 1.1-compatible markup, GitHub-flavored Markdown/HTML, shell/XML validation.

---

### Task 1: Create the vector assets

**Files:**
- Create: `assets/brand/fbcd-wordmark-dark.svg`
- Create: `assets/brand/fbcd-wordmark-light.svg`

1. Draw the FBCD letters with thick closed paths and a consistent right slant.
2. Add the accent rule and low-emphasis subtitle.
3. Validate both files as XML and confirm identical viewBox values.

### Task 2: Integrate the README header

**Files:**
- Modify: `README.md`

1. Add a centered `<picture>` block with dark and light sources.
2. Preserve accessible alt text and a fixed display width.
3. Verify every referenced asset exists and run `git diff --check`.

### Task 3: Render and review

**Files:**
- Verify: `assets/brand/fbcd-wordmark-dark.svg`
- Verify: `assets/brand/fbcd-wordmark-light.svg`

1. Render both SVGs to PNG using an available local renderer.
2. Inspect letter recognition, clipping, spacing, theme contrast, and small-size legibility.
3. Adjust paths if either theme is unclear, then repeat validation.
