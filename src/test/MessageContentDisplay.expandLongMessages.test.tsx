import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => {} },
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));

import { MessageContentDisplay } from "../components/messageRenderer/MessageContentDisplay";
import { ExpandKeyProvider } from "@/contexts/CaptureExpandContext";
import { useExpandRegistry } from "@/store/expandRegistryStore";
import { useAppStore } from "@/store/useAppStore";

/**
 * "Expand long messages by default" (#574): an opt-in, persisted view
 * setting that only changes the starting state of a long message's text.
 * A message's own Show more / Show less choice wins, and the other
 * collapsibles (here a long markdown table) keep their own default.
 */

const LONG_TEXT = Array.from({ length: 20 }, (_, i) => `line ${i + 1}`).join("\n");
const LONG_TABLE = ["| a |", "| - |", "| 1 |", "| 2 |", "| 3 |", "| 4 |"].join("\n");

const wrapper = ({ children }: { children: ReactNode }) => <ExpandKeyProvider value="m-1">{children}</ExpandKeyProvider>;

beforeEach(() => {
  localStorage.clear();
  useExpandRegistry.getState().clearAll();
  useAppStore.setState({ expandLongMessages: false });
});

afterEach(cleanup);

describe("expand long messages setting", () => {
  it("is off by default, and the toggle persists across a reload of settings.json", async () => {
    await useAppStore.getState().loadUpdateSettings();
    expect(useAppStore.getState().expandLongMessages).toBe(false);

    await act(async () => useAppStore.getState().toggleExpandLongMessages());
    await vi.waitFor(() => expect(localStorage.getItem("webui:settings.json:expandLongMessages")).toBe("true"));
    useAppStore.setState({ expandLongMessages: false });
    await useAppStore.getState().loadUpdateSettings();
    expect(useAppStore.getState().expandLongMessages).toBe(true);
  });
});

describe("long message text", () => {
  it("always renders full long user message without a Show more button", () => {
    render(<MessageContentDisplay content={LONG_TEXT} messageType="user" />, { wrapper });
    expect(screen.queryByRole("button", { name: /messageContentDisplay\.(showMore|showLess)/ })).toBeNull();
    expect(screen.getByText(/line 20/)).toBeInTheDocument();
  });

  it("always renders full long assistant message without a Show more button", () => {
    render(<MessageContentDisplay content={LONG_TEXT} messageType="assistant" />, { wrapper });
    expect(screen.queryByRole("button", { name: /messageContentDisplay\.(showMore|showLess)/ })).toBeNull();
    expect(screen.getByText(/line 20/)).toBeInTheDocument();
  });

  it("renders full markdown tables without truncating rows", () => {
    render(<MessageContentDisplay content={LONG_TABLE} messageType="assistant" />, { wrapper });
    expect(screen.queryByRole("button", { name: /messageContentDisplay\.showMoreRows/ })).toBeNull();
    expect(screen.getByText("4")).toBeInTheDocument();
  });
});
