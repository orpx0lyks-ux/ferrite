import { expect, test } from "vitest";
import { baseName, dirName, isWithin, join, rebase, toUrl } from "./paths";

test("chemins", () => {
  expect([baseName("a/b.rs"), dirName("a/b.rs"), dirName("b.rs"), join("", "x"), join("a", "x")]).toEqual([
    "b.rs", "a", "", "x", "a/x",
  ]);
  expect(isWithin("src2/a", "src")).toBe(false);
  expect(rebase("src/a/b.rs", "src/a", "lib")).toBe("lib/b.rs");
  expect(rebase("src/ab.rs", "src/a", "lib")).toBe("src/ab.rs");
});

test("barre d'adresse", () => {
  expect(toUrl("docs.rs/tokio")).toBe("https://docs.rs/tokio");
  expect(toUrl("localhost:3000/x")).toBe("http://localhost:3000/x");
  expect(toUrl("http://a.b")).toBe("http://a.b");
  expect(toUrl("rust vec push")).toBe("https://duckduckgo.com/?q=rust%20vec%20push");
  expect(toUrl("javascript:alert(1)")).toMatch(/^https:\/\/duckduckgo/);
});
