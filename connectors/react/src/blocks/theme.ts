import type { CSSProperties } from "react";

/** Editorial, minimalist design tokens backed by `--arca-*` CSS custom properties. */
export interface ArcaBlockTheme {
  readonly fontSans: string;
  readonly fontMono: string;
  readonly bodyFontSize: string;
  readonly codeFontSize: string;
  readonly captionFontSize: string;
  readonly headingFontSizes: Readonly<Record<1 | 2 | 3 | 4 | 5 | 6, string>>;
  readonly surface: string;
  readonly surfaceSubtle: string;
  readonly surfaceElevated: string;
  readonly codeBackground: string;
  readonly codeHeaderBackground: string;
  readonly equationBackground: string;
  readonly blockquoteBackground: string;
  readonly blockquoteAccent: string;
  readonly tableHeaderBackground: string;
  readonly border: string;
  readonly tableBorder: string;
  readonly accent: string;
  readonly text: string;
  readonly textMuted: string;
  readonly danger: string;
  readonly radius: string;
  readonly radiusSm: string;
  readonly blockGap: string;
  readonly slotGap: string;
  readonly indentStep: string;
  readonly listGutterWidth: string;
  readonly documentPadding: string;
  readonly chartPalette: readonly string[];
}

export interface ArcaCalloutTone {
  readonly variant: string;
  readonly defaultIcon: string;
  readonly accent: string;
  readonly background: string;
  readonly border: string;
}

const SAFE_CSS_COLOR_LITERAL =
  "(?:#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})|(?:rgb|rgba|hsl|hsla)\\([0-9.,% \t/+-]+\\)|[a-zA-Z]{3,32})";

const SAFE_CSS_COLOR_PATTERN = new RegExp(
  `^(?:${SAFE_CSS_COLOR_LITERAL}|var\\(--[a-zA-Z0-9_-]+(?:[ \\t]*,[ \\t]*${SAFE_CSS_COLOR_LITERAL})?\\))$`,
);

/** Validates a CSS color token against safe literals to prevent CSS injection. */
export function sanitizeCssColor(raw: string | null | undefined): string | null {
  if (!raw) {
    return null;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 96 || /[\r\n]/.test(trimmed)) {
    return null;
  }
  if (!SAFE_CSS_COLOR_PATTERN.test(trimmed)) {
    return null;
  }
  return trimmed;
}

/** Sober editorial default theme using translucent neutral alpha surfaces for light & dark ergonomics. */
export const DEFAULT_ARCA_BLOCK_THEME: ArcaBlockTheme = Object.freeze({
  fontSans:
    'ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif',
  fontMono:
    'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace',
  bodyFontSize: "15px",
  codeFontSize: "13px",
  captionFontSize: "12px",
  headingFontSizes: Object.freeze({
    1: "28px",
    2: "22px",
    3: "19px",
    4: "16px",
    5: "15px",
    6: "14px",
  }),
  surface: "rgba(128, 128, 128, 0.06)",
  surfaceSubtle: "rgba(128, 128, 128, 0.08)",
  surfaceElevated: "transparent",
  codeBackground: "rgba(128, 128, 128, 0.08)",
  codeHeaderBackground: "rgba(128, 128, 128, 0.12)",
  equationBackground: "rgba(139, 92, 246, 0.08)",
  blockquoteBackground: "rgba(128, 128, 128, 0.06)",
  blockquoteAccent: "rgba(59, 130, 246, 0.65)",
  tableHeaderBackground: "rgba(128, 128, 128, 0.11)",
  border: "rgba(128, 128, 128, 0.24)",
  tableBorder: "rgba(128, 128, 128, 0.28)",
  accent: "#2563eb",
  text: "inherit",
  textMuted: "rgba(128, 128, 128, 0.85)",
  danger: "#dc2626",
  radius: "8px",
  radiusSm: "5px",
  blockGap: "10px",
  slotGap: "6px",
  indentStep: "24px",
  listGutterWidth: "24px",
  documentPadding: "16px 20px",
  chartPalette: Object.freeze([
    "#2563eb",
    "#0d9488",
    "#4f46e5",
    "#d97706",
    "#7c3aed",
    "#16a34a",
    "#db2777",
    "#0891b2",
  ]),
});

/** Merges partial theme token overrides onto `DEFAULT_ARCA_BLOCK_THEME`. */
export function mergeArcaBlockTheme(
  overrides?: Partial<ArcaBlockTheme>,
): ArcaBlockTheme {
  if (!overrides) {
    return DEFAULT_ARCA_BLOCK_THEME;
  }
  return Object.freeze({
    ...DEFAULT_ARCA_BLOCK_THEME,
    ...overrides,
    headingFontSizes: overrides.headingFontSizes
      ? Object.freeze({
          ...DEFAULT_ARCA_BLOCK_THEME.headingFontSizes,
          ...overrides.headingFontSizes,
        })
      : DEFAULT_ARCA_BLOCK_THEME.headingFontSizes,
    chartPalette: overrides.chartPalette
      ? Object.freeze([...overrides.chartPalette])
      : DEFAULT_ARCA_BLOCK_THEME.chartPalette,
  });
}

/**
 * Produces CSS custom-property declarations (`--arca-*`) from an `ArcaBlockTheme`
 * suitable for spreading onto a container `style` prop.
 */
export function arcaThemeStyleVariables(
  theme: Partial<ArcaBlockTheme> = DEFAULT_ARCA_BLOCK_THEME,
): CSSProperties {
  const resolved = mergeArcaBlockTheme(theme);
  return {
    "--arca-font-sans": resolved.fontSans,
    "--arca-font-mono": resolved.fontMono,
    "--arca-body-font-size": resolved.bodyFontSize,
    "--arca-code-font-size": resolved.codeFontSize,
    "--arca-caption-font-size": resolved.captionFontSize,
    "--arca-surface": resolved.surface,
    "--arca-surface-subtle": resolved.surfaceSubtle,
    "--arca-surface-elevated": resolved.surfaceElevated,
    "--arca-code-bg": resolved.codeBackground,
    "--arca-code-header-bg": resolved.codeHeaderBackground,
    "--arca-equation-bg": resolved.equationBackground,
    "--arca-blockquote-bg": resolved.blockquoteBackground,
    "--arca-blockquote-accent": resolved.blockquoteAccent,
    "--arca-table-header-bg": resolved.tableHeaderBackground,
    "--arca-border": resolved.border,
    "--arca-table-border": resolved.tableBorder,
    "--arca-accent": resolved.accent,
    "--arca-text": resolved.text,
    "--arca-text-muted": resolved.textMuted,
    "--arca-danger": resolved.danger,
    "--arca-radius": resolved.radius,
    "--arca-radius-sm": resolved.radiusSm,
    "--arca-block-gap": resolved.blockGap,
    "--arca-slot-gap": resolved.slotGap,
    "--arca-indent-step": resolved.indentStep,
    "--arca-list-gutter": resolved.listGutterWidth,
    "--arca-document-padding": resolved.documentPadding,
  } as CSSProperties;
}

/** Returns `undefined` when `unstyled` is `true` so zero inline aesthetic styles are emitted. */
export function arcaStyled(
  unstyled: boolean,
  style: CSSProperties,
): CSSProperties | undefined {
  return unstyled ? undefined : style;
}

/** Resolves heading font size for levels `1..=6`. */
export function resolveThemeHeadingSize(
  theme: ArcaBlockTheme,
  level: number,
): string {
  const clamped = Math.min(6, Math.max(1, Math.trunc(level))) as
    | 1
    | 2
    | 3
    | 4
    | 5
    | 6;
  return theme.headingFontSizes[clamped] ?? theme.bodyFontSize;
}

/** Resolves a cyclic chart bar color from `theme.chartPalette`. */
export function resolveThemeChartColor(
  theme: ArcaBlockTheme,
  index: number,
): string {
  const palette = theme.chartPalette;
  if (palette.length === 0) {
    return theme.accent;
  }
  const safeIndex = Math.abs(Math.trunc(index)) % palette.length;
  return palette[safeIndex]!;
}

/** Resolves editorial callout tone colors and default icon by `variant` and optional `background_color`. */
export function resolveCalloutTone(
  variant: string | null,
  backgroundColorCss: string | null,
): ArcaCalloutTone {
  const normalized = variant?.trim().toLowerCase() ?? "note";
  let accent = "#4f46e5";
  let background = "rgba(79, 70, 229, 0.09)";
  let border = "rgba(79, 70, 229, 0.28)";
  let defaultIcon = "📝";

  switch (normalized) {
    case "info":
      accent = "#2563eb";
      background = "rgba(37, 99, 235, 0.09)";
      border = "rgba(37, 99, 235, 0.28)";
      defaultIcon = "ℹ️";
      break;
    case "warning":
    case "caution":
      accent = "#d97706";
      background = "rgba(217, 119, 6, 0.10)";
      border = "rgba(217, 119, 6, 0.30)";
      defaultIcon = "⚠️";
      break;
    case "tip":
    case "success":
      accent = "#16a34a";
      background = "rgba(22, 163, 74, 0.09)";
      border = "rgba(22, 163, 74, 0.28)";
      defaultIcon = "💡";
      break;
    case "danger":
    case "error":
    case "alert":
      accent = "#dc2626";
      background = "rgba(220, 38, 38, 0.09)";
      border = "rgba(220, 38, 38, 0.28)";
      defaultIcon = "⛔";
      break;
    default:
      break;
  }

  const safeBg = sanitizeCssColor(backgroundColorCss);
  return Object.freeze({
    variant: normalized.length > 0 ? normalized : "note",
    defaultIcon,
    accent,
    background: safeBg ?? background,
    border,
  });
}
