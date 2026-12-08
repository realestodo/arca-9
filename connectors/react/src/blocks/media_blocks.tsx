import React, {
  createElement,
  memo,
  useCallback,
  useSyncExternalStore,
  type ReactNode,
} from "react";

import type { CborValue } from "@arca9/collab/client";

import type { ArcaBlockDataSource } from "./data_source";
import { parseArcaBlockStyle, validateRemoteMediaUrl } from "./derivations";
import type { ArcaEditorController } from "./editor_controller";
import type { ArcaBlockRenderContext, ArcaBlockRendererRegistry } from "./registry";
import { ArcaBlockTextEditor } from "./rich_text";
import { arcaStyled, sanitizeCssColor } from "./theme";
import {
  normalizeArcaHexId,
  readBlockFieldValue,
  readBlockFloatField,
  readBlockMapField,
  readBlockOwnedTextId,
  readBlockStringField,
  type ArcaBlockActions,
  type ArcaBlockNodeSnapshot,
  type ArcaEditorShortcutOptions,
  type ArcaEmbedProviderId,
  type ArcaMediaBoxAlignment,
  type ArcaMediaUrlMode,
  type ArcaMediaUrlPolicy,
} from "./types";

// MARK: - Shared Media Resolution & Isolated Caption

export const DEFAULT_ARCA_EMBED_PROVIDERS: readonly ArcaEmbedProviderId[] =
  Object.freeze(["youtube", "vimeo", "loom", "figma"]);

export interface ArcaResolvedEmbedPlayer {
  readonly provider: ArcaEmbedProviderId;
  readonly embedUrl: string;
  readonly title: string;
}

const YOUTUBE_VIDEO_ID_PATTERN = /^[A-Za-z0-9_-]{11}$/;
const VIMEO_VIDEO_ID_PATTERN = /^\d{1,15}$/;
const VIMEO_HASH_PATTERN = /^[A-Za-z0-9]{6,32}$/;
const LOOM_VIDEO_ID_PATTERN = /^[A-Fa-f0-9]{16,64}$/;
const FIGMA_ALLOWED_PATH_PREFIXES = [
  "/file/",
  "/design/",
  "/proto/",
  "/board/",
  "/slides/",
  "/deck/",
  "/make/",
] as const;
const DIRECT_VIDEO_EXT_PATTERN = /\.(?:mp4|webm|mov|m4v|ogv|ogg|m3u8)$/i;

function parseYouTubeStartSeconds(raw: string | null): number | null {
  if (!raw) {
    return null;
  }
  const trimmed = raw.trim().toLowerCase();
  if (/^\d+$/.test(trimmed)) {
    const secs = Number(trimmed);
    return Number.isSafeInteger(secs) && secs > 0 && secs <= 604_800 ? secs : null;
  }
  const hms = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s?)?$/.exec(trimmed);
  if (!hms || (!hms[1] && !hms[2] && !hms[3])) {
    return null;
  }
  const total =
    Number(hms[1] ?? "0") * 3600 +
    Number(hms[2] ?? "0") * 60 +
    Number(hms[3] ?? "0");
  return Number.isSafeInteger(total) && total > 0 && total <= 604_800 ? total : null;
}

function isAllowedFigmaContentPath(pathname: string): boolean {
  return FIGMA_ALLOWED_PATH_PREFIXES.some(
    (prefix) => pathname.startsWith(prefix) && pathname.length > prefix.length,
  );
}

/**
 * Resolves an allowlisted external video/embed URL (`youtube`, `vimeo`, `loom`, `figma`) to a
 * canonical HTTPS sandboxed `<iframe>` embed URL (`ADR-0031` Item 1). Fails closed (`null`) for
 * non-allowlisted hosts, malformed paths, credentials in URLs, or non-HTTP(S) schemes.
 */
export function resolveArcaEmbedPlayer(
  rawUrl: string | null | undefined,
  allowedProviders: readonly ArcaEmbedProviderId[] = DEFAULT_ARCA_EMBED_PROVIDERS,
): ArcaResolvedEmbedPlayer | null {
  if (typeof rawUrl !== "string" || allowedProviders.length === 0) {
    return null;
  }
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (
    (parsed.protocol !== "https:" && parsed.protocol !== "http:") ||
    parsed.username.length > 0 ||
    parsed.password.length > 0
  ) {
    return null;
  }
  const allowed = new Set(allowedProviders);
  const host = parsed.hostname.toLowerCase();
  const segments = parsed.pathname.split("/").filter((seg) => seg.length > 0);

  if (
    allowed.has("youtube") &&
    (host === "youtu.be" ||
      host === "youtube.com" ||
      host === "www.youtube.com" ||
      host === "m.youtube.com" ||
      host === "music.youtube.com" ||
      host === "youtube-nocookie.com" ||
      host === "www.youtube-nocookie.com")
  ) {
    let videoId: string | null = null;
    if (host === "youtu.be") {
      videoId = segments[0] ?? null;
    } else if (parsed.pathname === "/watch") {
      videoId = parsed.searchParams.get("v");
    } else if (
      segments.length >= 2 &&
      (segments[0] === "embed" || segments[0] === "shorts" || segments[0] === "live")
    ) {
      videoId = segments[1] ?? null;
    }
    if (videoId && YOUTUBE_VIDEO_ID_PATTERN.test(videoId)) {
      const start =
        parseYouTubeStartSeconds(parsed.searchParams.get("start")) ??
        parseYouTubeStartSeconds(parsed.searchParams.get("t"));
      const embedUrl =
        start !== null
          ? `https://www.youtube-nocookie.com/embed/${videoId}?start=${start}`
          : `https://www.youtube-nocookie.com/embed/${videoId}`;
      return Object.freeze({
        provider: "youtube",
        embedUrl,
        title: "YouTube",
      });
    }
    return null;
  }

  if (
    allowed.has("vimeo") &&
    (host === "vimeo.com" || host === "www.vimeo.com" || host === "player.vimeo.com")
  ) {
    let videoId: string | null = null;
    let hashParam = parsed.searchParams.get("h");
    if (host === "player.vimeo.com") {
      if (segments.length >= 2 && segments[0] === "video") {
        videoId = segments[1] ?? null;
      }
    } else if (segments.length >= 1 && VIMEO_VIDEO_ID_PATTERN.test(segments[0]!)) {
      videoId = segments[0]!;
      if (!hashParam && segments.length >= 2 && VIMEO_HASH_PATTERN.test(segments[1]!)) {
        hashParam = segments[1]!;
      }
    } else if (segments.length >= 2 && segments[0] === "video") {
      videoId = segments[1] ?? null;
    } else if (segments.length >= 3 && segments[0] === "channels") {
      videoId = segments[2] ?? null;
    } else if (segments.length >= 3 && segments[0] === "manage" && segments[1] === "videos") {
      videoId = segments[2] ?? null;
    } else if (segments.length >= 4 && segments[0] === "groups" && segments[2] === "videos") {
      videoId = segments[3] ?? null;
    }
    if (videoId && VIMEO_VIDEO_ID_PATTERN.test(videoId)) {
      const safeHash =
        hashParam && VIMEO_HASH_PATTERN.test(hashParam) ? hashParam : null;
      const embedUrl = safeHash
        ? `https://player.vimeo.com/video/${videoId}?h=${encodeURIComponent(safeHash)}`
        : `https://player.vimeo.com/video/${videoId}`;
      return Object.freeze({
        provider: "vimeo",
        embedUrl,
        title: "Vimeo",
      });
    }
    return null;
  }

  if (allowed.has("loom") && (host === "loom.com" || host === "www.loom.com")) {
    if (
      segments.length >= 2 &&
      (segments[0] === "share" || segments[0] === "embed") &&
      LOOM_VIDEO_ID_PATTERN.test(segments[1]!)
    ) {
      return Object.freeze({
        provider: "loom",
        embedUrl: `https://www.loom.com/embed/${segments[1]!}`,
        title: "Loom",
      });
    }
    return null;
  }

  if (allowed.has("figma") && (host === "figma.com" || host === "www.figma.com")) {
    let targetParsed = parsed;
    if (parsed.pathname === "/embed") {
      const innerRaw = parsed.searchParams.get("url");
      if (!innerRaw) {
        return null;
      }
      try {
        const inner = new URL(innerRaw);
        const innerHost = inner.hostname.toLowerCase();
        if (
          (inner.protocol !== "https:" && inner.protocol !== "http:") ||
          inner.username.length > 0 ||
          inner.password.length > 0 ||
          (innerHost !== "figma.com" && innerHost !== "www.figma.com")
        ) {
          return null;
        }
        targetParsed = inner;
      } catch {
        return null;
      }
    }
    if (!isAllowedFigmaContentPath(targetParsed.pathname)) {
      return null;
    }
    const canonicalTarget = `https://www.figma.com${targetParsed.pathname}${targetParsed.search}`;
    return Object.freeze({
      provider: "figma",
      embedUrl: `https://www.figma.com/embed?embed_host=arca9&url=${encodeURIComponent(canonicalTarget)}`,
      title: "Figma",
    });
  }

  return null;
}

function isDirectVideoUrl(url: string, mediaType: string | null): boolean {
  if (mediaType && mediaType.toLowerCase().startsWith("video/")) {
    return true;
  }
  if (/^blob:https?:\/\//i.test(url)) {
    return true;
  }
  try {
    const parsed = new URL(url);
    return DIRECT_VIDEO_EXT_PATTERN.test(parsed.pathname);
  } catch {
    return false;
  }
}

export interface ArcaResolvedMediaInfo {
  readonly url: string | null;
  readonly resolvedViaAssetRef: boolean;
  readonly displayUrl: string | null;
  readonly alt: string | null;
  readonly assetRef: string | null;
  readonly provider: string | null;
  readonly sourceKind: string | null;
  readonly fileName: string | null;
  readonly mediaType: string | null;
  readonly byteLength: bigint | null;
  readonly widthPx: number | null;
  readonly widthPercent: number | null;
  readonly widthCss: string | null;
  readonly align: ArcaMediaBoxAlignment;
}

const MEDIA_PERCENT_WIDTH_PATTERN = /^(\d+(?:\.\d+)?)%$/;

function parseMediaWidth(block: ArcaBlockNodeSnapshot): {
  readonly widthPx: number | null;
  readonly widthPercent: number | null;
  readonly widthCss: string | null;
} {
  if (block.typeId === "core.audio") {
    return { widthPx: null, widthPercent: null, widthCss: null };
  }
  const rawWidthStr = readBlockStringField(block, "width");
  if (rawWidthStr !== null) {
    const trimmed = rawWidthStr.trim();
    const pctMatch = MEDIA_PERCENT_WIDTH_PATTERN.exec(trimmed);
    if (pctMatch) {
      const parsedPct = Number(pctMatch[1]);
      if (Number.isFinite(parsedPct) && parsedPct > 0) {
        const clampedPct = Math.min(100, Math.max(10, parsedPct));
        return {
          widthPx: null,
          widthPercent: clampedPct,
          widthCss: `${clampedPct}%`,
        };
      }
      return { widthPx: null, widthPercent: null, widthCss: null };
    }
  }
  const rawWidth = readBlockFloatField(block, "width");
  if (rawWidth !== null && Number.isFinite(rawWidth) && rawWidth > 0) {
    const clampedPx = Math.min(960, Math.max(80, rawWidth));
    return {
      widthPx: clampedPx,
      widthPercent: null,
      widthCss: `${clampedPx}px`,
    };
  }
  return { widthPx: null, widthPercent: null, widthCss: null };
}

function validateHostBlobUrl(raw: string | null | undefined): string | null {
  if (!raw) {
    return null;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }
  if (/^blob:https?:\/\/[^\s"'<>]+$/i.test(trimmed)) {
    try {
      const inner = new URL(trimmed.slice(5));
      if (
        (inner.protocol === "http:" || inner.protocol === "https:") &&
        inner.hostname.length > 0
      ) {
        return trimmed;
      }
    } catch {
      return null;
    }
    return null;
  }
  return validateRemoteMediaUrl(trimmed);
}

function formatByteLength(byteLength: bigint | null): string | null {
  if (byteLength === null || byteLength < 0n) {
    return null;
  }
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = Number(byteLength);
  if (!Number.isFinite(value)) {
    return `${byteLength.toString()} B`;
  }
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  return idx === 0 ? `${Math.round(value)} B` : `${value.toFixed(1)} ${units[idx]}`;
}

function shortBlobHex(bytes: Uint8Array): string {
  const len = Math.min(6, bytes.byteLength);
  let out = "";
  for (let i = 0; i < len; i += 1) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

function normalizeArcaMediaUrlMode(value: unknown): ArcaMediaUrlMode {
  if (
    value === "allow-external" ||
    value === "resolved-only" ||
    value === "asset-ref-only"
  ) {
    return value;
  }
  // Fail-closed on malformed runtime values.
  return "asset-ref-only";
}

/**
 * Resolves the effective `ArcaMediaUrlMode` for a block definition (`typeId`, optional
 * `schemaVersion`). Precedence:
 * 1. `policy === undefined` -> `"allow-external"`.
 * 2. String `policy` -> validated mode (fail-closed `"asset-ref-only"` if malformed).
 * 3. Object `policy` -> own-property `${typeId}@${schemaVersion}` (when `schemaVersion !== undefined`),
 *    then own-property `typeId`, then `policy.default` (all validated fail-closed to `"asset-ref-only"`).
 */
export function resolveArcaMediaUrlMode(
  policy: ArcaMediaUrlPolicy | undefined,
  typeId: string,
  schemaVersion?: number,
): ArcaMediaUrlMode {
  if (policy === undefined) {
    return "allow-external";
  }
  if (typeof policy === "string") {
    return normalizeArcaMediaUrlMode(policy);
  }
  if (typeof policy !== "object" || policy === null) {
    return "asset-ref-only";
  }
  const byDef = policy.byDefinition;
  if (byDef !== undefined && byDef !== null && typeof byDef === "object") {
    if (schemaVersion !== undefined) {
      const versionedKey = `${typeId}@${schemaVersion}`;
      if (Object.prototype.hasOwnProperty.call(byDef, versionedKey)) {
        return normalizeArcaMediaUrlMode(byDef[versionedKey]);
      }
    }
    if (Object.prototype.hasOwnProperty.call(byDef, typeId)) {
      return normalizeArcaMediaUrlMode(byDef[typeId]);
    }
  }
  return normalizeArcaMediaUrlMode(policy.default);
}

export function resolveArcaMediaInfo(
  context: ArcaBlockRenderContext,
): ArcaResolvedMediaInfo {
  const { block, actions } = context;
  const style = parseArcaBlockStyle(block);
  // Preserve explicit empty string `""` for decorative WCAG images (`alt !== null`).
  const alt = readBlockStringField(block, "alt");
  const rawAssetRef = readBlockStringField(block, "asset_ref")?.trim() ?? null;
  const assetRef = rawAssetRef && rawAssetRef.length > 0 ? rawAssetRef : null;
  const directUrl = readBlockStringField(block, "url")?.trim() ?? null;
  const sourceUrl = readBlockStringField(block, "source_url")?.trim() ?? null;
  const provider = readBlockStringField(block, "provider")?.trim() ?? null;
  const sourceKind = readBlockStringField(block, "source_kind")?.trim() ?? null;
  const fileName = readBlockStringField(block, "name")?.trim() ?? null;

  let blobSha256: Uint8Array | null = null;
  let blobByteLength: bigint | null = null;
  let blobMediaType: string | null = null;
  let blobExternalUrl: string | null = null;

  const blobVal = readBlockFieldValue(block, "blob");
  if (blobVal && blobVal.kind === "map") {
    for (const [k, v] of blobVal.value) {
      if (k.kind !== "text") {
        continue;
      }
      if (k.value === "sha256" && v.kind === "bytes") {
        blobSha256 = v.value;
      } else if (
        k.value === "byte_length" &&
        (v.kind === "uint" || v.kind === "nint")
      ) {
        blobByteLength = v.value;
      } else if (k.value === "media_type" && v.kind === "text") {
        blobMediaType = v.value;
      } else if (k.value === "external_url" && v.kind === "text") {
        blobExternalUrl = v.value;
      }
    }
  }

  const normalizedMediaType =
    blobMediaType && blobMediaType.length > 0 ? blobMediaType : null;

  const mode: ArcaMediaUrlMode = resolveArcaMediaUrlMode(
    actions.mediaUrlPolicy,
    block.typeId,
    block.schemaVersion,
  );

  // Precedence (ADR-0023 Amd. 1 + mediaUrlPolicy):
  // 1. asset_ref via host resolveAssetURL (strict http:/https: ONLY — never javascript:/data:/blob:)
  // 2. ("allow-external" only) validated direct url -> source_url -> blob.external_url (strict http:/https:)
  // 3. ("allow-external" and "resolved-only" only) host resolveBlobURL(blob.sha256, blob.media_type)
  let resolvedAssetUrl: string | null = null;
  if (assetRef !== null && actions.resolveAssetURL) {
    const candidate = actions.resolveAssetURL(assetRef, {
      blockId: context.blockId,
      typeId: block.typeId,
      mediaType: normalizedMediaType,
    });
    if (typeof candidate === "string") {
      resolvedAssetUrl = validateRemoteMediaUrl(candidate);
    }
  }

  let validatedRemoteUrl: string | null = null;
  if (mode === "allow-external" && resolvedAssetUrl === null) {
    const remoteCandidates = [directUrl, sourceUrl, blobExternalUrl];
    for (const candidate of remoteCandidates) {
      if (candidate) {
        const safe = validateRemoteMediaUrl(candidate);
        if (safe !== null) {
          validatedRemoteUrl = safe;
          break;
        }
      }
    }
  }

  let resolvedBlobUrl: string | null = null;
  if (
    mode !== "asset-ref-only" &&
    resolvedAssetUrl === null &&
    validatedRemoteUrl === null &&
    blobSha256 &&
    blobMediaType
  ) {
    resolvedBlobUrl = validateHostBlobUrl(
      actions.resolveBlobURL?.(blobSha256, blobMediaType) ?? null,
    );
  }

  const resolvedUrl = resolvedAssetUrl ?? validatedRemoteUrl ?? resolvedBlobUrl;
  let displayUrl: string | null = resolvedUrl;
  if (displayUrl === null && assetRef !== null) {
    displayUrl = assetRef;
  } else if (displayUrl === null && mode !== "asset-ref-only" && blobSha256) {
    displayUrl = `blob:${shortBlobHex(blobSha256)}…`;
  }

  const { widthPx, widthPercent, widthCss } = parseMediaWidth(block);

  return Object.freeze({
    url: resolvedUrl,
    resolvedViaAssetRef: resolvedAssetUrl !== null,
    displayUrl,
    alt,
    assetRef,
    provider: provider && provider.length > 0 ? provider : null,
    sourceKind: sourceKind && sourceKind.length > 0 ? sourceKind : null,
    fileName: fileName && fileName.length > 0 ? fileName : null,
    mediaType: normalizedMediaType,
    byteLength: blobByteLength,
    widthPx,
    widthPercent,
    widthCss,
    align: style.mediaAlign ?? "left",
  });
}

export interface ArcaMediaCaptionViewProps {
  readonly captionTextId: string;
  readonly blockId?: string | null;
  readonly dataSource: ArcaBlockDataSource;
  readonly isEditable: boolean;
  readonly canEditInline: boolean;
  readonly controller?: ArcaEditorController | null;
  readonly actions: ArcaBlockActions;
  readonly unstyled: boolean;
  readonly focusedTextId: string | null;
  readonly onFocusText: (textId: string | null) => void;
  readonly onBlurText?: (textId: string) => void;
  readonly linkSchemes?: readonly string[];
  readonly shortcuts?: ArcaEditorShortcutOptions;
}

/**
 * Isolated caption component so the parent media container never subscribes to
 * `caption` text mutations, and `React.memo` compares stable primitive/callback props.
 */
export const ArcaMediaCaptionView = memo(function ArcaMediaCaptionView({
  captionTextId,
  blockId = null,
  dataSource,
  isEditable,
  canEditInline,
  controller = null,
  actions,
  unstyled,
  focusedTextId,
  onFocusText,
  onBlurText,
  linkSchemes,
  shortcuts,
}: ArcaMediaCaptionViewProps): React.ReactElement | null {
  const normalizedId = normalizeArcaHexId(captionTextId);
  const subscribeText = useCallback(
    (listener: () => void) => dataSource.subscribeText(normalizedId, listener),
    [dataSource, normalizedId],
  );
  const getText = useCallback(
    () => dataSource.getText(normalizedId),
    [dataSource, normalizedId],
  );
  const snapshot = useSyncExternalStore(subscribeText, getText, getText);

  if (!canEditInline && (!snapshot || snapshot.visibleText.length === 0)) {
    return null;
  }

  return createElement(
    "figcaption",
    {
      "data-arca-media-caption": "true",
      style: arcaStyled(unstyled, {
        marginTop: "6px",
        fontSize: "var(--arca-caption-font-size, 12px)",
        color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
      }),
    },
    createElement(ArcaBlockTextEditor, {
      textId: normalizedId,
      blockId,
      dataSource,
      isEditable,
      textPolicy: "rich",
      isCaption: true,
      controller,
      actions,
      unstyled,
      placeholder: canEditInline ? "Add a caption…" : undefined,
      ariaLabel: "Media caption",
      linkSchemes,
      shortcuts,
      focusedTextId,
      onFocusText,
      onBlurText,
    }),
  );
});

function ArcaMediaFrame({
  context,
  info,
  children,
}: {
  readonly context: ArcaBlockRenderContext;
  readonly info: ArcaResolvedMediaInfo;
  readonly children?: ReactNode;
}): React.ReactElement {
  const captionTextId = readBlockOwnedTextId(context.block, "caption");
  const justify =
    info.align === "center"
      ? "center"
      : info.align === "right"
        ? "flex-end"
        : "flex-start";

  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-media-align": info.align,
      style: arcaStyled(context.unstyled, {
        display: "flex",
        justifyContent: justify,
      }),
    },
    createElement(
      "figure",
      {
        "data-arca-media-figure": "true",
        style: arcaStyled(context.unstyled, {
          margin: 0,
          width: info.widthCss ?? "100%",
          maxWidth: "100%",
        }),
      },
      children,
      captionTextId !== null
        ? createElement(ArcaMediaCaptionView, {
            captionTextId,
            blockId: context.blockId,
            dataSource: context.dataSource,
            isEditable: context.isEditable,
            canEditInline: context.canEditInline,
            controller: context.editorController ?? null,
            actions: context.actions,
            unstyled: context.unstyled,
            focusedTextId: context.focusedTextId,
            onFocusText: context.setFocusedTextId,
            onBlurText: context.onBlurText,
            linkSchemes: context.linkSchemes,
            shortcuts: context.shortcuts,
          })
        : null,
    ),
  );
}

// MARK: - 1. core.image@1

function ArcaImageBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const info = resolveArcaMediaInfo(context);
  const altText = info.alt !== null ? info.alt : (info.fileName ?? info.provider ?? "Image");

  return createElement(
    ArcaMediaFrame,
    { context, info },
    info.url !== null
      ? createElement("img", {
          src: info.url,
          alt: altText,
          "data-arca-image": "true",
          style: arcaStyled(context.unstyled, {
            display: "block",
            width: "100%",
            height: "auto",
            borderRadius: "var(--arca-radius, 8px)",
            border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
          }),
        })
      : createElement(
          "div",
          {
            "data-arca-media-placeholder": "true",
            style: arcaStyled(context.unstyled, {
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "12px",
              padding: "12px",
              borderRadius: "var(--arca-radius, 8px)",
              border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
              background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
            }),
          },
          createElement(
            "div",
            null,
            createElement("strong", null, info.provider ?? "Image"),
            createElement(
              "div",
              {
                style: arcaStyled(context.unstyled, {
                  fontSize: "var(--arca-caption-font-size, 12px)",
                  color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                }),
              },
              info.displayUrl ?? "No valid image source",
            ),
          ),
        ),
  );
}

// MARK: - 2..5. core.video@1, core.audio@1, core.file@1, core.media-embed@1

function ArcaMediaCardBlock({
  context,
  kind,
  defaultTitle,
}: {
  readonly context: ArcaBlockRenderContext;
  readonly kind: "video" | "audio" | "file" | "embed";
  readonly defaultTitle: string;
}): React.ReactElement {
  const info = resolveArcaMediaInfo(context);
  const title = info.fileName ?? info.provider ?? defaultTitle;
  const formattedBytes = formatByteLength(info.byteLength);

  const mediaAriaLabel = info.alt && info.alt.length > 0 ? info.alt : undefined;
  let mediaEl: ReactNode = null;
  if (info.url !== null) {
    if (kind === "video") {
      if (info.resolvedViaAssetRef) {
        mediaEl = createElement("video", {
          src: info.url,
          controls: true,
          "aria-label": mediaAriaLabel,
          "data-arca-video": "true",
          style: arcaStyled(context.unstyled, {
            display: "block",
            width: "100%",
            borderRadius: "var(--arca-radius, 8px)",
            marginBottom: "8px",
          }),
        });
      } else {
        const embedPlayer = resolveArcaEmbedPlayer(
          info.url,
          context.actions.allowedEmbedProviders,
        );
        if (embedPlayer !== null) {
          mediaEl = createElement(
            "div",
            {
              "data-arca-embed-player": embedPlayer.provider,
              style: arcaStyled(context.unstyled, {
                position: "relative",
                width: "100%",
                aspectRatio: "16 / 9",
                borderRadius: "var(--arca-radius, 8px)",
                overflow: "hidden",
                marginBottom: "8px",
                border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
              }),
            },
            createElement("iframe", {
              src: embedPlayer.embedUrl,
              title: mediaAriaLabel ?? info.fileName ?? embedPlayer.title,
              sandbox:
                "allow-scripts allow-same-origin allow-presentation allow-popups",
              allow: "fullscreen; picture-in-picture",
              referrerPolicy: "strict-origin-when-cross-origin",
              loading: "lazy",
              "data-arca-embed-iframe": "true",
              "data-arca-embed-provider": embedPlayer.provider,
              style: arcaStyled(context.unstyled, {
                display: "block",
                width: "100%",
                height: "100%",
                border: 0,
              }),
            }),
          );
        } else if (isDirectVideoUrl(info.url, info.mediaType)) {
          mediaEl = createElement("video", {
            src: info.url,
            controls: true,
            "aria-label": mediaAriaLabel,
            "data-arca-video": "true",
            style: arcaStyled(context.unstyled, {
              display: "block",
              width: "100%",
              borderRadius: "var(--arca-radius, 8px)",
              marginBottom: "8px",
            }),
          });
        }
      }
    } else if (kind === "embed") {
      const embedPlayer = resolveArcaEmbedPlayer(
        info.url,
        context.actions.allowedEmbedProviders,
      );
      if (embedPlayer !== null) {
        mediaEl = createElement(
          "div",
          {
            "data-arca-embed-player": embedPlayer.provider,
            style: arcaStyled(context.unstyled, {
              position: "relative",
              width: "100%",
              aspectRatio: "16 / 9",
              borderRadius: "var(--arca-radius, 8px)",
              overflow: "hidden",
              marginBottom: "8px",
              border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
            }),
          },
          createElement("iframe", {
            src: embedPlayer.embedUrl,
            title: mediaAriaLabel ?? info.fileName ?? embedPlayer.title,
            sandbox:
              "allow-scripts allow-same-origin allow-presentation allow-popups",
            allow: "fullscreen; picture-in-picture",
            referrerPolicy: "strict-origin-when-cross-origin",
            loading: "lazy",
            "data-arca-embed-iframe": "true",
            "data-arca-embed-provider": embedPlayer.provider,
            style: arcaStyled(context.unstyled, {
              display: "block",
              width: "100%",
              height: "100%",
              border: 0,
            }),
          }),
        );
      }
    } else if (kind === "audio") {
      mediaEl = createElement("audio", {
        src: info.url,
        controls: true,
        "aria-label": mediaAriaLabel,
        "data-arca-audio": "true",
        style: arcaStyled(context.unstyled, {
          display: "block",
          width: "100%",
          marginBottom: "8px",
        }),
      });
    }
  }

  return createElement(
    ArcaMediaFrame,
    { context, info },
    mediaEl,
    createElement(
      "div",
      {
        "data-arca-media-card": kind,
        style: arcaStyled(context.unstyled, {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: "12px",
          padding: "10px 12px",
          borderRadius: "var(--arca-radius, 8px)",
          border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
          background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
        }),
      },
      createElement(
        "div",
        {
          style: arcaStyled(context.unstyled, { minWidth: 0, flex: "1 1 0%" }),
        },
        createElement(
          "div",
          {
            style: arcaStyled(context.unstyled, {
              display: "flex",
              alignItems: "center",
              gap: "6px",
              flexWrap: "wrap",
              fontWeight: 500,
            }),
          },
          createElement("span", null, title),
          info.sourceKind
            ? createElement(
                "span",
                {
                  "data-arca-media-badge": "source-kind",
                  style: arcaStyled(context.unstyled, {
                    fontSize: "11px",
                    fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
                    padding: "1px 6px",
                    borderRadius: "999px",
                    background:
                      "var(--arca-surface-subtle, rgba(128, 128, 128, 0.14))",
                  }),
                },
                info.sourceKind,
              )
            : null,
          formattedBytes
            ? createElement(
                "span",
                {
                  "data-arca-media-badge": "bytes",
                  style: arcaStyled(context.unstyled, {
                    fontSize: "11px",
                    fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
                    padding: "1px 6px",
                    borderRadius: "999px",
                    background:
                      "var(--arca-surface-subtle, rgba(128, 128, 128, 0.14))",
                  }),
                },
                formattedBytes,
              )
            : info.mediaType
              ? createElement(
                  "span",
                  {
                    "data-arca-media-badge": "mime",
                    style: arcaStyled(context.unstyled, {
                      fontSize: "11px",
                      fontFamily:
                        "var(--arca-font-mono, ui-monospace, monospace)",
                      padding: "1px 6px",
                      borderRadius: "999px",
                      background:
                        "var(--arca-surface-subtle, rgba(128, 128, 128, 0.14))",
                    }),
                  },
                  info.mediaType,
                )
              : null,
        ),
        createElement(
          "div",
          {
            style: arcaStyled(context.unstyled, {
              fontSize: "var(--arca-caption-font-size, 12px)",
              fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }),
          },
          info.displayUrl ?? "No source attached",
        ),
      ),
      info.url !== null
        ? createElement(
            "a",
            {
              href: info.url,
              target: "_blank",
              rel: "noopener noreferrer",
              "data-arca-media-open": "true",
              onClick: context.actions.onOpenMedia
                ? (event: React.MouseEvent<HTMLAnchorElement>) => {
                    event.preventDefault();
                    context.actions.onOpenMedia?.(context.blockId, info.url);
                  }
                : undefined,
              style: arcaStyled(context.unstyled, {
                flexShrink: 0,
                padding: "4px 10px",
                borderRadius: "var(--arca-radius-sm, 5px)",
                border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
                color: "inherit",
                textDecoration: "none",
                fontSize: "var(--arca-caption-font-size, 12px)",
              }),
            },
            "Open",
          )
        : context.actions.onOpenMedia
          ? createElement(
              "button",
              {
                type: "button",
                "data-arca-media-open": "true",
                onClick: () => {
                  context.actions.onOpenMedia?.(context.blockId, null);
                },
                style: arcaStyled(context.unstyled, {
                  flexShrink: 0,
                  padding: "4px 10px",
                  borderRadius: "var(--arca-radius-sm, 5px)",
                  border:
                    "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
                  background: "transparent",
                  color: "inherit",
                  cursor: "pointer",
                  fontSize: "var(--arca-caption-font-size, 12px)",
                }),
              },
              "Open",
            )
          : null,
    ),
  );
}

// MARK: - 6. core.excalidraw@1 (Native SVG Canvas)

const MAX_SAFE_COORDINATE = 1_000_000;

function clampCoordinate(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.min(MAX_SAFE_COORDINATE, Math.max(-MAX_SAFE_COORDINATE, value));
}

export interface ArcaExcalidrawElement {
  readonly key: string;
  readonly id: string;
  readonly type: string;
  readonly zOrderString: string | null;
  readonly zOrderInt: bigint | null;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly strokeColor: string;
  readonly backgroundColor: string | null;
  readonly strokeWidth: number;
  readonly text: string | null;
  readonly fontSize: number;
  readonly points: ReadonlyArray<readonly [number, number]>;
}

export interface ArcaExcalidrawRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface ArcaExcalidrawViewport {
  readonly scale: number;
  readonly offsetX: number;
  readonly offsetY: number;
  readonly canvasWidth: number;
  readonly canvasHeight: number;
}

function cborString(val: CborValue | undefined): string | null {
  return val && val.kind === "text" ? val.value : null;
}

function cborNumeric(val: CborValue | undefined): number | null {
  if (!val) {
    return null;
  }
  if (val.kind === "uint" || val.kind === "nint") {
    const n = Number(val.value);
    return Number.isFinite(n) ? n : null;
  }
  if (val.kind === "text") {
    const trimmed = val.value.trim();
    if (trimmed.length === 0) {
      return null;
    }
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

/** Parses one CBOR element entry from a `core.excalidraw@1` `elements` map. */
export function parseExcalidrawElement(
  key: string,
  value: CborValue,
): ArcaExcalidrawElement | null {
  if (value.kind !== "map") {
    return null;
  }
  const map = new Map<string, CborValue>();
  for (const [k, v] of value.value) {
    if (k.kind === "text") {
      map.set(k.value, v);
    }
  }
  const deletedVal = map.get("isDeleted");
  if (deletedVal && deletedVal.kind === "bool" && deletedVal.value) {
    return null;
  }

  const id = cborString(map.get("id")) ?? key;
  const type = (cborString(map.get("type")) ?? "rectangle").toLowerCase();
  const zOrderString = cborString(map.get("index"));
  const zVal = map.get("zIndex");
  const zOrderInt =
    zVal && (zVal.kind === "uint" || zVal.kind === "nint") ? zVal.value : null;

  const x = cborNumeric(map.get("x")) ?? 0;
  const y = cborNumeric(map.get("y")) ?? 0;
  const width = cborNumeric(map.get("width")) ?? 80;
  const height = cborNumeric(map.get("height")) ?? 48;
  const strokeColor =
    sanitizeCssColor(cborString(map.get("strokeColor"))) ?? "#1e293b";
  const rawBg = cborString(map.get("backgroundColor"));
  const backgroundColor =
    rawBg && rawBg.trim().toLowerCase() !== "transparent"
      ? sanitizeCssColor(rawBg)
      : null;
  const rawStrokeWidth = cborNumeric(map.get("strokeWidth")) ?? 2;
  const strokeWidth = Number.isFinite(rawStrokeWidth)
    ? Math.min(64, Math.max(1, rawStrokeWidth))
    : 2;
  const text = cborString(map.get("text"));
  const rawFontSize = cborNumeric(map.get("fontSize")) ?? 14;
  const fontSize = Number.isFinite(rawFontSize)
    ? Math.min(128, Math.max(10, rawFontSize))
    : 14;

  const points: Array<readonly [number, number]> = [];
  const rawPoints = map.get("points");
  if (rawPoints && rawPoints.kind === "array") {
    for (const pt of rawPoints.value) {
      if (pt.kind === "array" && pt.value.length >= 2) {
        const px = cborNumeric(pt.value[0]);
        const py = cborNumeric(pt.value[1]);
        if (px !== null && py !== null) {
          points.push(Object.freeze([px, py] as const));
        }
      }
    }
  }

  return Object.freeze({
    key,
    id,
    type,
    zOrderString,
    zOrderInt,
    x,
    y,
    width,
    height,
    strokeColor,
    backgroundColor,
    strokeWidth,
    text,
    fontSize,
    points: Object.freeze(points),
  });
}

function compareLex(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * Strict total weak order comparator (`BL4 B3`):
 * `(zOrderString == null ? 1 : 0, zOrderString ?? "", zOrderInt == null ? 1 : 0, zOrderInt ?? 0n, key)`.
 */
export function compareExcalidrawElements(
  lhs: ArcaExcalidrawElement,
  rhs: ArcaExcalidrawElement,
): number {
  const lhsStrRank = lhs.zOrderString === null ? 1 : 0;
  const rhsStrRank = rhs.zOrderString === null ? 1 : 0;
  if (lhsStrRank !== rhsStrRank) {
    return lhsStrRank - rhsStrRank;
  }
  const strCmp = compareLex(lhs.zOrderString ?? "", rhs.zOrderString ?? "");
  if (strCmp !== 0) {
    return strCmp;
  }
  const lhsIntRank = lhs.zOrderInt === null ? 1 : 0;
  const rhsIntRank = rhs.zOrderInt === null ? 1 : 0;
  if (lhsIntRank !== rhsIntRank) {
    return lhsIntRank - rhsIntRank;
  }
  const lhsInt = lhs.zOrderInt ?? 0n;
  const rhsInt = rhs.zOrderInt ?? 0n;
  if (lhsInt !== rhsInt) {
    return lhsInt < rhsInt ? -1 : 1;
  }
  return compareLex(lhs.key, rhs.key);
}

/** Sorts Excalidraw elements under the strict total weak z-order without mutating input. */
export function sortExcalidrawElements(
  elements: readonly ArcaExcalidrawElement[],
): readonly ArcaExcalidrawElement[] {
  return Object.freeze([...elements].sort(compareExcalidrawElements));
}

/**
 * Finite/overflow-safe bounding rectangle for an Excalidraw element.
 * Normalizes negative `width`/`height` on `line`/`arrow` (and shapes) without `points`
 * to `[min(x, x+w), max(x, x+w)]` and `[min(y, y+h), max(y, y+h)]`.
 */
export function computeExcalidrawElementBounds(
  element: ArcaExcalidrawElement,
): ArcaExcalidrawRect {
  const sx = clampCoordinate(element.x);
  const sy = clampCoordinate(element.y);
  if (element.points.length > 0) {
    const first = element.points[0]!;
    let minX = sx + clampCoordinate(first[0]);
    let maxX = minX;
    let minY = sy + clampCoordinate(first[1]);
    let maxY = minY;
    for (let i = 1; i < element.points.length; i += 1) {
      const pt = element.points[i]!;
      const px = sx + clampCoordinate(pt[0]);
      const py = sy + clampCoordinate(pt[1]);
      if (px < minX) minX = px;
      if (px > maxX) maxX = px;
      if (py < minY) minY = py;
      if (py > maxY) maxY = py;
    }
    return Object.freeze({
      x: minX,
      y: minY,
      width: Math.max(1, maxX - minX),
      height: Math.max(1, maxY - minY),
    });
  }

  const sw = clampCoordinate(element.width);
  const sh = clampCoordinate(element.height);
  const x2 = sx + sw;
  const y2 = sy + sh;
  const minX = Math.min(sx, x2);
  const maxX = Math.max(sx, x2);
  const minY = Math.min(sy, y2);
  const maxY = Math.max(sy, y2);
  return Object.freeze({
    x: minX,
    y: minY,
    width: Math.max(1, maxX - minX),
    height: Math.max(1, maxY - minY),
  });
}

/** Computes a guaranteed-finite viewport transform for fitting `elements` into `(canvasWidth, canvasHeight)`. */
export function computeExcalidrawViewport(
  elements: readonly ArcaExcalidrawElement[],
  canvasWidth = 600,
  canvasHeight = 240,
): ArcaExcalidrawViewport {
  const padding = 20;
  const safeCanvasW =
    Number.isFinite(canvasWidth) && canvasWidth > 8 ? canvasWidth : 600;
  const safeCanvasH =
    Number.isFinite(canvasHeight) && canvasHeight > 8 ? canvasHeight : 240;

  if (elements.length === 0) {
    return Object.freeze({
      scale: 1,
      offsetX: padding,
      offsetY: padding,
      canvasWidth: safeCanvasW,
      canvasHeight: safeCanvasH,
    });
  }

  const firstBounds = computeExcalidrawElementBounds(elements[0]!);
  let minX = firstBounds.x;
  let minY = firstBounds.y;
  let maxX = firstBounds.x + firstBounds.width;
  let maxY = firstBounds.y + firstBounds.height;

  for (let i = 1; i < elements.length; i += 1) {
    const b = computeExcalidrawElementBounds(elements[i]!);
    if (b.x < minX) minX = b.x;
    if (b.y < minY) minY = b.y;
    if (b.x + b.width > maxX) maxX = b.x + b.width;
    if (b.y + b.height > maxY) maxY = b.y + b.height;
  }

  const unionW = Math.max(1, maxX - minX);
  const unionH = Math.max(1, maxY - minY);
  const availableW = Math.max(1, safeCanvasW - padding * 2);
  const availableH = Math.max(1, safeCanvasH - padding * 2);

  const rawScale = Math.min(availableW / unionW, availableH / unionH, 1.5);
  const scale = Number.isFinite(rawScale) && rawScale > 0 ? rawScale : 1;

  const drawnW = unionW * scale;
  const drawnH = unionH * scale;
  const rawOffsetX = (safeCanvasW - drawnW) * 0.5 - minX * scale;
  const rawOffsetY = (safeCanvasH - drawnH) * 0.5 - minY * scale;

  return Object.freeze({
    scale,
    offsetX: Number.isFinite(rawOffsetX) ? rawOffsetX : padding,
    offsetY: Number.isFinite(rawOffsetY) ? rawOffsetY : padding,
    canvasWidth: safeCanvasW,
    canvasHeight: safeCanvasH,
  });
}

function mapViewportPoint(
  vp: ArcaExcalidrawViewport,
  px: number,
  py: number,
): readonly [number, number] {
  const cx = clampCoordinate(px);
  const cy = clampCoordinate(py);
  const mx = cx * vp.scale + vp.offsetX;
  const my = cy * vp.scale + vp.offsetY;
  return [
    Number.isFinite(mx) ? mx : vp.offsetX,
    Number.isFinite(my) ? my : vp.offsetY,
  ];
}

function resolveCanvasBackground(block: ArcaBlockNodeSnapshot): string | null {
  const appState = readBlockFieldValue(block, "app_state");
  if (!appState || appState.kind !== "map") {
    return null;
  }
  for (const [k, v] of appState.value) {
    if (k.kind === "text" && k.value === "viewBackgroundColor" && v.kind === "text") {
      return sanitizeCssColor(v.value);
    }
  }
  return null;
}

function renderExcalidrawSvgElement(
  el: ArcaExcalidrawElement,
  vp: ArcaExcalidrawViewport,
): ReactNode {
  const bounds = computeExcalidrawElementBounds(el);
  const [rx, ry] = mapViewportPoint(vp, bounds.x, bounds.y);
  const rw = Math.max(2, bounds.width * vp.scale);
  const rh = Math.max(2, bounds.height * vp.scale);
  const strokeW = Math.max(1, el.strokeWidth * Math.min(vp.scale, 1.25));
  const fill = el.backgroundColor ?? "none";

  switch (el.type) {
    case "rectangle":
      return createElement("rect", {
        key: el.key,
        x: rx,
        y: ry,
        width: rw,
        height: rh,
        rx: Math.min(6, Math.min(rw, rh) * 0.15),
        fill,
        stroke: el.strokeColor,
        strokeWidth: strokeW,
      });

    case "ellipse":
      return createElement("ellipse", {
        key: el.key,
        cx: rx + rw * 0.5,
        cy: ry + rh * 0.5,
        rx: rw * 0.5,
        ry: rh * 0.5,
        fill,
        stroke: el.strokeColor,
        strokeWidth: strokeW,
      });

    case "diamond": {
      const midX = rx + rw * 0.5;
      const midY = ry + rh * 0.5;
      const pts = `${midX},${ry} ${rx + rw},${midY} ${midX},${ry + rh} ${rx},${midY}`;
      return createElement("polygon", {
        key: el.key,
        points: pts,
        fill,
        stroke: el.strokeColor,
        strokeWidth: strokeW,
      });
    }

    case "line":
    case "arrow":
    case "freedraw": {
      const sx = clampCoordinate(el.x);
      const sy = clampCoordinate(el.y);
      const mappedPoints: Array<readonly [number, number]> =
        el.points.length > 0
          ? el.points.map(([px, py]) =>
              mapViewportPoint(vp, sx + clampCoordinate(px), sy + clampCoordinate(py)),
            )
          : [
              mapViewportPoint(vp, sx, sy),
              mapViewportPoint(
                vp,
                sx + clampCoordinate(el.width),
                sy + clampCoordinate(el.height),
              ),
            ];
      const polyStr = mappedPoints.map(([px, py]) => `${px},${py}`).join(" ");
      const lineNode = createElement("polyline", {
        points: polyStr,
        fill: "none",
        stroke: el.strokeColor,
        strokeWidth: strokeW,
        strokeLinecap: "round",
        strokeLinejoin: "round",
      });
      if (el.type !== "arrow" || mappedPoints.length < 2) {
        return createElement("g", { key: el.key }, lineNode);
      }
      const tip = mappedPoints[mappedPoints.length - 1]!;
      const prev = mappedPoints[mappedPoints.length - 2]!;
      const angle = Math.atan2(tip[1] - prev[1], tip[0] - prev[0]);
      const headLen = Math.max(7, 10 * Math.min(vp.scale, 1.2));
      const wing = Math.PI / 6;
      const leftX = tip[0] - headLen * Math.cos(angle - wing);
      const leftY = tip[1] - headLen * Math.sin(angle - wing);
      const rightX = tip[0] - headLen * Math.cos(angle + wing);
      const rightY = tip[1] - headLen * Math.sin(angle + wing);
      return createElement(
        "g",
        { key: el.key },
        lineNode,
        createElement("polyline", {
          points: `${leftX},${leftY} ${tip[0]},${tip[1]} ${rightX},${rightY}`,
          fill: "none",
          stroke: el.strokeColor,
          strokeWidth: strokeW,
          strokeLinecap: "round",
          strokeLinejoin: "round",
        }),
      );
    }

    case "text":
      return createElement(
        "text",
        {
          key: el.key,
          x: rx,
          y: ry + Math.max(10, el.fontSize * vp.scale),
          fill: el.strokeColor,
          fontSize: Math.max(10, el.fontSize * vp.scale),
        },
        el.text ?? "",
      );

    default:
      return createElement("rect", {
        key: el.key,
        x: rx,
        y: ry,
        width: rw,
        height: rh,
        fill,
        stroke: el.strokeColor,
        strokeWidth: strokeW,
      });
  }
}

function ArcaExcalidrawBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const rawElements = readBlockMapField(context.block, "elements");
  const parsed: ArcaExcalidrawElement[] = [];
  for (const [k, v] of rawElements) {
    const el = parseExcalidrawElement(k, v);
    if (el) {
      parsed.push(el);
    }
  }
  const elements = sortExcalidrawElements(parsed);
  const fileCount = readBlockMapField(context.block, "files").size;
  const bg = resolveCanvasBackground(context.block);
  const vp = computeExcalidrawViewport(elements, 600, 240);

  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-excalidraw": "true",
      "data-arca-excalidraw-count": String(elements.length),
      style: arcaStyled(context.unstyled, {
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
        overflow: "hidden",
      }),
    },
    createElement(
      "div",
      {
        "data-arca-excalidraw-header": "true",
        style: arcaStyled(context.unstyled, {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "6px 12px",
          borderBottom: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
          background: "var(--arca-code-header-bg, rgba(128, 128, 128, 0.12))",
          fontSize: "var(--arca-caption-font-size, 12px)",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
        }),
      },
      createElement("span", null, "Excalidraw Canvas"),
      createElement(
        "span",
        {
          style: arcaStyled(context.unstyled, {
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          }),
        },
        fileCount > 0
          ? `${elements.length} ${elements.length === 1 ? "element" : "elements"} · ${fileCount} ${fileCount === 1 ? "file" : "files"}`
          : `${elements.length} ${elements.length === 1 ? "element" : "elements"}`,
      ),
    ),
    elements.length === 0
      ? createElement(
          "div",
          {
            "data-arca-excalidraw-empty": "true",
            style: arcaStyled(context.unstyled, {
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              height: "120px",
              fontSize: "var(--arca-caption-font-size, 12px)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
              background: bg ?? "var(--arca-surface, rgba(128, 128, 128, 0.06))",
            }),
          },
          "Empty canvas",
        )
      : createElement(
          "svg",
          {
            role: "img",
            "aria-label": "Excalidraw Canvas",
            viewBox: `0 0 ${vp.canvasWidth} ${vp.canvasHeight}`,
            width: "100%",
            height: vp.canvasHeight,
            style: arcaStyled(context.unstyled, {
              display: "block",
              background: bg ?? "var(--arca-surface-elevated, transparent)",
            }),
          },
          ...elements.map((el) => renderExcalidrawSvgElement(el, vp)),
        ),
  );
}

/** Registers all 6 official media & canvas block renderers (`@1`). */
export function registerOfficialMediaBlocks(
  registry: ArcaBlockRendererRegistry,
): void {
  registry.register(
    "core.image",
    (context) => createElement(ArcaImageBlock, { context }),
    1,
  );
  registry.register(
    "core.video",
    (context) =>
      createElement(ArcaMediaCardBlock, {
        context,
        kind: "video",
        defaultTitle: "Video",
      }),
    1,
  );
  registry.register(
    "core.audio",
    (context) =>
      createElement(ArcaMediaCardBlock, {
        context,
        kind: "audio",
        defaultTitle: "Audio",
      }),
    1,
  );
  registry.register(
    "core.file",
    (context) =>
      createElement(ArcaMediaCardBlock, {
        context,
        kind: "file",
        defaultTitle: "File Attachment",
      }),
    1,
  );
  registry.register(
    "core.media-embed",
    (context) =>
      createElement(ArcaMediaCardBlock, {
        context,
        kind: "embed",
        defaultTitle: "Embedded Media",
      }),
    1,
  );
  registry.register(
    "core.excalidraw",
    (context) => createElement(ArcaExcalidrawBlock, { context }),
    1,
  );
}
