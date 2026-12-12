import React, {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";
import type {
  ArcaPresenceController,
  ArcaPresencePeer,
  ArcaPresenceSnapshot,
} from "@arca9/collab/client";

import { utf16OffsetToScalarIndex, type ArcaBlockDataSource } from "./data_source";
import type { ArcaEditorController } from "./editor_controller";
import { measurePresence, placePresenceLabel, type PresenceBox } from "./presence_geometry";

/** A controller belongs to the host's session. Views only subscribe to it. */
export type ArcaViewPresence = Pick<ArcaPresenceController, "getSnapshot" | "subscribe" | "setSelection">;

export interface ArcaPresenceOptions {
  /** Milliseconds after the last movement. Zero keeps active labels visible. Default 3500. */
  readonly labelTimeoutMs?: number;
  /** Defaults to the viewer's motion preference. Set false to always disable motion. */
  readonly animate?: boolean;
  /** Non-interactive label contents. Use the participant list for interactive controls. */
  readonly renderLabel?: (peer: ArcaPresencePeer) => ReactNode;
}

export function useArcaPresence(presence: ArcaViewPresence): ArcaPresenceSnapshot {
  return useSyncExternalStore(presence.subscribe, presence.getSnapshot, presence.getSnapshot);
}

export interface ArcaParticipantListProps {
  readonly presence: ArcaViewPresence;
  readonly followSessionIdHex?: string | null;
  /** Omit for a non-interactive list. Receives null when stopped or the followed peer leaves. */
  readonly onFollowChange?: (sessionIdHex: string | null) => void;
  readonly renderParticipant?: (peer: ArcaPresencePeer, following: boolean) => ReactNode;
  readonly className?: string;
  readonly style?: CSSProperties;
  readonly "aria-label"?: string;
}

export function ArcaParticipantList({
  presence, followSessionIdHex, onFollowChange, renderParticipant, className, style,
  "aria-label": ariaLabel = "Collaborators",
}: ArcaParticipantListProps): React.ReactElement {
  const { peers } = useArcaPresence(presence);
  useEffect(() => {
    if (followSessionIdHex && !peers.some(p => p.sessionIdHex === followSessionIdHex)) {
      onFollowChange?.(null);
    }
  }, [followSessionIdHex, onFollowChange, peers]);

  return (
    <ul data-arca-participants="" aria-label={ariaLabel} className={className}
      style={{ display: "flex", gap: 6, flexWrap: "wrap", listStyle: "none", padding: 0, margin: 0, ...style }}>
      {peers.map(peer => {
        const { sessionIdHex, profile, status } = peer;
        const following = followSessionIdHex === sessionIdHex;
        const content = renderParticipant ? renderParticipant(peer, following) : (
          <>
            <span aria-hidden="true" style={{
              width: 9, height: 9, borderRadius: "50%", flexShrink: 0,
              backgroundColor: status === "active" ? profile.color : "transparent",
              border: "2px solid " + profile.color, boxSizing: "border-box",
            }} />
            <bdi style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{profile.name}</bdi>
            {profile.kind === "agent" && <span>Agent</span>}
            {status === "idle" && <span>Idle</span>}
            {onFollowChange && <strong>{following ? "Stop following" : "Follow"}</strong>}
          </>
        );
        const common = { display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12, maxWidth: "100%" };
        return (
          <li key={sessionIdHex} data-arca-participant={sessionIdHex} data-arca-kind={profile.kind}
            data-arca-status={status} style={{ minWidth: 0, maxWidth: "100%" }}>
            {onFollowChange ? (
              <button type="button" aria-pressed={following}
                aria-label={`${following ? "Stop following" : "Follow"} ${profile.name}, ${profile.kind}, ${status}`}
                onClick={() => onFollowChange(following ? null : sessionIdHex)}
                style={{
                  ...common, color: "inherit", fontFamily: "inherit", cursor: "pointer",
                  borderRadius: 16, minHeight: 28, padding: "4px 10px",
                  border: "1px solid " + (following ? profile.color : "var(--arca-border, #8886)"),
                  background: following ? profile.color + "1a" : "transparent",
                }}>{content}</button>
            ) : <span style={common}>{content}</span>}
          </li>
        );
      })}
    </ul>
  );
}

function publishEditorSelection(
  container: HTMLElement, dataSource: ArcaBlockDataSource,
  editor: ArcaEditorController, presence: ArcaViewPresence,
): () => void {
  const clear = () => presence.setSelection(null);
  const publish = () => {
    // A single presence range belongs to one text. For a multi-block
    // selection publish only its moving end, never a fabricated span.
    const focus = editor.getDocumentSelection()?.focus;
    const state = editor.getSelection();
    const textIdHex = focus?.textId ?? state?.textId;
    const text = textIdHex && dataSource.getText(textIdHex);
    if (!textIdHex || !text) return clear();
    if (focus) {
      const index = utf16OffsetToScalarIndex(text.visibleText, focus.utf16);
      presence.setSelection({ textIdHex, startScalar: index, endScalar: index }, text.visibleText);
    } else if (state) {
      const active = container.ownerDocument.activeElement;
      if (!container.contains(active) || active?.getAttribute("data-arca-text-id") !== textIdHex) return clear();
      presence.setSelection({
        textIdHex, startScalar: state.startScalar, endScalar: state.endScalar,
      }, text.visibleText);
    }
  };
  const unsubscribe = editor.subscribeSelection(publish);
  container.addEventListener("focusout", clear);
  if (container.contains(container.ownerDocument.activeElement)) publish();
  return () => {
    unsubscribe();
    container.removeEventListener("focusout", clear);
    clear();
  };
}

// Black or white text at WCAG AA contrast against the validated sRGB profile color.
function labelInk(color: string): string {
  const linear = (i: number) => {
    const c = parseInt(color.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(1) + 0.7152 * linear(3) + 0.0722 * linear(5) > 0.179 ? "#000" : "#fff";
}

function PresenceMarker({ peer, options, animate }: {
  peer: ArcaPresencePeer;
  options?: ArcaPresenceOptions;
  animate: boolean;
}): React.ReactElement {
  const { profile, selection, status } = peer;
  const timeout = options?.labelTimeoutMs ?? 3500;
  const [hidden, setHidden] = useState(false);
  useEffect(() => {
    setHidden(false);
    if (timeout > 0 && status === "active") {
      const timer = setTimeout(() => setHidden(true), timeout);
      return () => clearTimeout(timer);
    }
  }, [selection?.textIdHex, selection?.startScalar, selection?.endScalar, timeout, status]);
  return (
    <div data-arca-presence-peer={peer.sessionIdHex} data-arca-kind={profile.kind}
      style={{ visibility: "hidden", color: profile.color }}>
      <div data-arca-presence-selection="" style={{ opacity: "var(--arca-presence-selection-opacity, 0.2)" }} />
      <div data-arca-presence-caret="" style={{
        position: "absolute", top: 0, left: 0, width: "var(--arca-presence-caret-width, 2px)",
        backgroundColor: "currentColor", borderRadius: 1, boxShadow: "0 0 0 .5px #fff9",
        opacity: status === "idle" ? 0.45 : 1,
      }} />
      <div data-arca-presence-label="" style={{
        position: "absolute", top: 0, left: 0, width: "max-content", maxWidth: "min(100%, 20ch)",
        boxSizing: "border-box", padding: "3px 7px", color: labelInk(profile.color),
        backgroundColor: profile.color, boxShadow: "0 1px 4px #0002",
        font: "600 11px/15px var(--arca-font-sans, system-ui)", whiteSpace: "nowrap",
        overflow: "hidden", textOverflow: "ellipsis", opacity: hidden || status === "idle" ? 0 : 1,
        transition: animate ? "opacity 150ms ease" : "none",
      }}>
        {options?.renderLabel ? options.renderLabel(peer) : (
          <>{profile.kind === "agent" && "Agent · "}<bdi>{profile.name}</bdi></>
        )}
      </div>
    </div>
  );
}

const translate = ({ x, y }: PresenceBox) => `translate(${x}px,${y}px)`;
const useBrowserLayout = typeof window === "undefined" ? useEffect : useLayoutEffect;

interface LayerProps {
  presence: ArcaViewPresence;
  editor: ArcaEditorController;
  dataSource: ArcaBlockDataSource;
  editable: boolean;
  options?: ArcaPresenceOptions;
  followSessionIdHex?: string | null;
}

export function ArcaPresenceLayer({
  presence, editor, dataSource, editable, options, followSessionIdHex,
}: LayerProps): React.ReactElement {
  const layerRef = useRef<HTMLDivElement>(null);
  const { peers } = useArcaPresence(presence);
  const [reduced, setReduced] = useState(true);
  const animate = options?.animate !== false && !reduced;
  const followed = useRef<string | null>(null);
  const repaint = useRef<((motion: boolean) => void) | null>(null);
  const hasMarkers = peers.some(p => p.selection !== null);

  useEffect(() => {
    const view = layerRef.current?.ownerDocument.defaultView;
    const query = view?.matchMedia?.("(prefers-reduced-motion: reduce)");
    if (!query) return;
    const change = () => setReduced(query.matches);
    change();
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  useEffect(() => {
    const container = layerRef.current?.parentElement;
    if (container && editable) return publishEditorSelection(container, dataSource, editor, presence);
  }, [dataSource, editable, editor, presence]);

  useBrowserLayout(() => {
    const layer = layerRef.current;
    const container = layer?.parentElement;
    if (!layer || !container) return;
    if (!peers.some(p => p.sessionIdHex === followSessionIdHex && p.selection)) followed.current = null;
    if (!hasMarkers) return;
    // Geometry lives entirely in the decorative layer. Measuring and moving
    // it never reconciles the document or mutates the active native range.
    const paint = (motion: boolean) => {
      const occupied: PresenceBox[] = [];
      for (const peer of peers) {
        const { selection, sessionIdHex } = peer;
        if (!selection) continue;
        const marker = layer.querySelector<HTMLElement>(`[data-arca-presence-peer="${sessionIdHex}"]`)!;
        const host = container.querySelector<HTMLElement>(`[data-arca-text-id="${selection.textIdHex}"]`);
        const geometry = host && measurePresence(host, selection, layer);
        if (!geometry) {
          marker.style.visibility = "hidden";
          continue;
        }
        const { caret, rects } = geometry;
        const highlights = marker.querySelector<HTMLElement>("[data-arca-presence-selection]")!;
        const line = marker.querySelector<HTMLElement>("[data-arca-presence-caret]")!;
        const label = marker.querySelector<HTMLElement>("[data-arca-presence-label]")!;
        const visible = caret.y + caret.height > container.scrollTop &&
          caret.y < container.scrollTop + container.clientHeight;
        const flag = visible && placePresenceLabel(caret, label.offsetWidth, label.offsetHeight,
          layer.clientWidth, layer.clientHeight, occupied, container.scrollTop);
        const moving = motion && marker.style.visibility === "visible" && sessionIdHex !== followSessionIdHex;
        const transition = moving ? "transform 85ms cubic-bezier(.23,1,.32,1)" : "";
        line.style.transition = transition;
        line.style.transform = translate(caret);
        line.style.height = caret.height + "px";
        marker.style.visibility = "visible";
        label.style.visibility = flag ? "inherit" : "hidden";
        if (flag) {
          if (peer.status === "active") occupied.push(flag);
          label.style.transition = animate ? [transition, "opacity 150ms ease"].filter(Boolean).join(", ") : "none";
          label.style.transform = translate(flag);
          const above = flag.y + flag.height <= caret.y;
          const left = flag.x < caret.x;
          label.style.borderRadius = !above && flag.y < caret.y + caret.height ? "6px" : above
            ? (left ? "6px 6px 1px 6px" : "6px 6px 6px 1px")
            : (left ? "6px 1px 6px 6px" : "1px 6px 6px 6px");
        }
        while (highlights.childElementCount > rects.length) highlights.lastElementChild!.remove();
        rects.forEach((rect, i) => {
          const box = highlights.children.item(i) as HTMLElement | null
            ?? highlights.appendChild(layer.ownerDocument.createElement("div"));
          Object.assign(box.style, {
            position: "absolute", top: 0, left: 0, background: "currentColor",
            transform: translate(rect), width: rect.width + "px", height: rect.height + "px",
          });
        });
        if (sessionIdHex === followSessionIdHex) {
          const key = [sessionIdHex, selection.textIdHex, selection.endScalar].join("/");
          if (key !== followed.current) {
            followed.current = key;
            line.scrollIntoView?.({ block: "nearest", inline: "nearest", behavior: animate ? "smooth" : "instant" });
          }
        }
      }
    };
    repaint.current = paint;
    paint(animate);
    return () => { repaint.current = null; };
  }, [hasMarkers, peers, followSessionIdHex, animate, options?.renderLabel]);

  // Observe only while needed. Reinstalling ResizeObserver on every message
  // would interrupt every transition with its initial size notification.
  useBrowserLayout(() => {
    const layer = layerRef.current;
    const container = layer?.parentElement;
    const view = layer?.ownerDocument.defaultView;
    if (!hasMarkers || !layer || !container || !view?.requestAnimationFrame) return;
    let frame: number | undefined;
    const schedule = () => {
      if (frame === undefined) frame = view.requestAnimationFrame(() => {
        frame = undefined;
        repaint.current?.(false);
      });
    };
    const mutations = new view.MutationObserver(records => {
      if (records.some(r => !layer.contains(r.target))) schedule();
    });
    mutations.observe(container, { subtree: true, attributes: true, childList: true, characterData: true });
    const resize = view.ResizeObserver && new view.ResizeObserver(schedule);
    resize?.observe(container);
    container.addEventListener("scroll", schedule, true);
    container.addEventListener("load", schedule, true);
    layer.ownerDocument.fonts?.addEventListener("loadingdone", schedule);
    view.addEventListener("resize", schedule);
    return () => {
      mutations.disconnect();
      resize?.disconnect();
      container.removeEventListener("scroll", schedule, true);
      container.removeEventListener("load", schedule, true);
      layer.ownerDocument.fonts?.removeEventListener("loadingdone", schedule);
      view.removeEventListener("resize", schedule);
      if (frame !== undefined) view.cancelAnimationFrame(frame);
    };
  }, [hasMarkers]);

  // The document's own scrollport must clip the visuals. Clipping the absolute
  // layer would permanently hide every caret below the first screenful.
  return (
    <div ref={layerRef} data-arca-presence-layer="" aria-hidden="true" style={{
      position: "absolute", inset: 0, overflow: "visible", pointerEvents: "none",
      userSelect: "none", zIndex: "var(--arca-presence-z-index, 2)",
    }}>
      {peers.map(peer => peer.selection && (
        <PresenceMarker key={peer.sessionIdHex} peer={peer} options={options} animate={animate} />
      ))}
    </div>
  );
}
