import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { isMacOS, isTauri } from "@/utils/platform";

interface TitlebarRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface TitlebarRegionsPayload {
  dragRects: TitlebarRect[];
  excludeRects: TitlebarRect[];
  viewportWidth: number;
  viewportHeight: number;
  paused: boolean;
}

const DRAG_ROOT_SELECTOR = '[data-tauri-drag-region]:not([data-tauri-drag-region="false"])';
const EXCLUDE_SELECTOR = [
  '[data-tauri-drag-region="false"]',
  "button",
  "a",
  "input",
  "select",
  "textarea",
  '[role="button"]',
  '[role="tab"]',
  '[role="menuitem"]',
  '[role="combobox"]',
  '[role="textbox"]',
  '[contenteditable="true"]',
].join(", ");

const OVERLAY_SELECTOR = [
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[data-radix-popper-content-wrapper]',
  '[data-state="open"][role="listbox"]',
].join(", ");

const round1 = (value: number): number => Math.round(value * 10) / 10;

function collectTitlebarRegions(): TitlebarRegionsPayload {
  const viewportWidth = round1(document.documentElement.clientWidth || window.innerWidth);
  const viewportHeight = round1(document.documentElement.clientHeight || window.innerHeight);
  const paused = document.querySelector(OVERLAY_SELECTOR) !== null;

  const dragRects: TitlebarRect[] = [];
  const excludeRects: TitlebarRect[] = [];

  if (!paused) {
    const roots = document.querySelectorAll<HTMLElement>(DRAG_ROOT_SELECTOR);
    for (const root of roots) {
      const rootRect = root.getBoundingClientRect();
      if (rootRect.width <= 0 || rootRect.height <= 0) continue;

      dragRects.push({
        x: round1(rootRect.left),
        y: round1(rootRect.top),
        width: round1(rootRect.width),
        height: round1(rootRect.height),
      });

      const excluded = root.querySelectorAll<HTMLElement>(EXCLUDE_SELECTOR);
      for (const el of excluded) {
        const rect = el.getBoundingClientRect();
        const left = Math.max(rect.left, rootRect.left);
        const top = Math.max(rect.top, rootRect.top);
        const right = Math.min(rect.right, rootRect.right);
        const bottom = Math.min(rect.bottom, rootRect.bottom);
        const width = right - left;
        const height = bottom - top;
        if (width <= 0 || height <= 0) continue;

        excludeRects.push({
          x: round1(left),
          y: round1(top),
          width: round1(width),
          height: round1(height),
        });
      }
    }
  }

  return {
    dragRects,
    excludeRects,
    viewportWidth,
    viewportHeight,
    paused,
  };
}

/**
 * Syncs `[data-tauri-drag-region]` and interactive control rects to the native
 * macOS AppKit `NSEvent` local monitor so titlebar dragging and double-click
 * zoom run synchronously at `t = 0 ms` instead of waiting on async WKWebView IPC.
 */
export function useMacosTitlebarDrag(): void {
  useEffect(() => {
    if (!isTauri() || !isMacOS()) return;

    let rafId: number | null = null;
    let lastSignature = "";

    const flush = () => {
      rafId = null;
      const payload = collectTitlebarRegions();
      const signature = JSON.stringify(payload);
      if (signature === lastSignature) return;
      lastSignature = signature;
      void invoke("set_titlebar_drag_regions", { payload }).catch(() => {
        // Ignore transient errors while a window is closing.
      });
    };

    const schedule = () => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(flush);
    };

    // Sync immediately and once more after layout settles.
    flush();
    schedule();

    const resizeObserver =
      typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
    resizeObserver?.observe(document.documentElement);

    const mutationObserver =
      typeof MutationObserver !== "undefined" ? new MutationObserver(schedule) : null;
    if (mutationObserver && document.body) {
      mutationObserver.observe(document.body, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["class", "style", "data-state", "data-tauri-drag-region", "aria-expanded", "hidden"],
      });
    }

    const onScrollCapture = (event: Event) => {
      const target = event.target;
      if (target instanceof Element && target.closest(DRAG_ROOT_SELECTOR)) {
        schedule();
      }
    };

    window.addEventListener("resize", schedule, { passive: true });
    document.addEventListener("scroll", onScrollCapture, { capture: true, passive: true });

    return () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
      window.removeEventListener("resize", schedule);
      document.removeEventListener("scroll", onScrollCapture, { capture: true });
    };
  }, []);
}
