import { describe, expect, it } from "vitest";
import { buildPin, buildProposal, isCapturableUrl, isPdfUrl, normalizeLink, pageTextFile, safeFilename, sha256Hex, uploadMeta, type PageSnapshot } from "../src/capture";

const snap: PageSnapshot = {
  url: "https://claude.ai/chat/synthetic",
  title: "Synthetic chat",
  selection: "  Exactly this,\n  word for word.  ",
  model: null,
  text: "body text",
};
const now = new Date("2000-01-02T03:04:05.000Z");

describe("capture builders", () => {
  it("pins url and title with the click time and optional link", () => {
    expect(buildPin(snap, "FT-12", now)).toEqual({
      url: snap.url,
      title: snap.title,
      site: "claude.ai",
      pinnedAt: "2000-01-02T03:04:05.000Z",
      link: "FT-12",
    });
  });

  it("keeps the selection word for word and marks it a proposal", async () => {
    const p = await buildProposal("decision", { ...snap, model: "Synthetic Model" }, now);
    expect(p.words).toBe(snap.selection);
    expect(p.status).toBe("proposal");
    expect(p.model).toBe("Synthetic Model");
    expect(p.wordsSha256).toBe(await sha256Hex(snap.selection));
    expect(p.wordsSha256).toHaveLength(64);
  });

  it("never invents a model name", async () => {
    expect((await buildProposal("review", snap, now)).model).toBeNull();
  });

  it("refuses an empty selection", async () => {
    await expect(buildProposal("review", { ...snap, selection: "  " }, now)).rejects.toThrow();
  });

  it("validates ticket and decision links", () => {
    expect(normalizeLink(" ft-12 ")).toBe("FT-12");
    expect(normalizeLink("F-058.1")).toBe("F-058.1");
    expect(normalizeLink("")).toBeNull();
    expect(() => normalizeLink("hello")).toThrow();
  });

  it("marks uploads as outside data", () => {
    expect(uploadMeta("file", null, now)).toMatchObject({ outside: true, url: null, source: "file" });
  });

  it("recognises capturable pages and pdfs", () => {
    expect(isCapturableUrl("https://example.invalid/x")).toBe(true);
    expect(isCapturableUrl("chrome://settings")).toBe(false);
    expect(isCapturableUrl(undefined)).toBe(false);
    expect(isPdfUrl("https://example.invalid/a/B.PDF?x=1")).toBe(true);
    expect(isPdfUrl("https://example.invalid/a")).toBe(false);
  });

  it("makes safe filenames and page files", async () => {
    expect(safeFilename("a/b c:d", ".txt")).toBe("a-b-c-d.txt");
    expect(safeFilename("///", ".txt")).toBe("capture.txt");
    const f = pageTextFile(snap, now);
    expect(f.filename.endsWith(".txt")).toBe(true);
    expect(await f.blob.text()).toContain("body text");
  });
});
