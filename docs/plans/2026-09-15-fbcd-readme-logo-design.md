# FBCD README Logo Design

## Goal

为 GitHub README 提供清晰、厚重、可缩放的 FBCD 品牌字标，并延续 CLI 中 `FBCD // EVENT HORIZON` 的识别语义。

## Visual direction

- 主体是横向、右倾、厚笔画的 `FBCD` 几何字标。
- 主字母由封闭 SVG 路径组成，不依赖系统字体，也不模拟细线 ASCII 字符。
- 保留 CLI 的工程感和速度感，但优先保证小尺寸下的字母辨识度。
- 使用短荧光绿基线作为品牌强调，不使用模糊发光、渐变或复杂背景。
- 副标题为 `EVENT HORIZON · RESEARCH INFRASTRUCTURE`，视觉权重明显低于主字标。

## Theme strategy

- 深色版本：近白主字、灰色副标题、荧光绿强调。
- 浅色版本：深石墨主字、灰色副标题、较深绿色强调。
- README 通过 `<picture>` 和 `prefers-color-scheme` 自动选择版本。
- 两个 SVG 使用相同 viewBox 和几何路径，确保主题切换时布局不跳动。

## Repository integration

- 品牌资产放在 `assets/brand/`。
- README 顶部用 Logo 替换纯文字一级标题，并保留文本描述与安全边界。
- SVG 保持透明背景，避免在 GitHub、Codex 和本地 Markdown 预览中出现不一致卡片底色。

## Verification

- 校验 SVG XML 可解析、viewBox 相同、主字标不包含 `<text>`。
- 渲染深色与浅色 PNG 进行人工视觉检查。
- 校验 README 引用路径存在，Markdown diff 无空白错误。
