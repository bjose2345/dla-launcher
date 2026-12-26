import { describe, expect, it } from "vitest";

import type { AudioFilesRow } from "./audioFiles";
import { findInName, rowsFound, searchKey, tracksFound } from "./audioSearch";

describe("findInName", () => {
  const marked = (name: string, typed: string) => {
    const at = findInName(name, searchKey(typed));
    return at && name.slice(...at);
  };

  it("finds a part of a name whatever its case and width, as it is written there", () => {
    expect(marked("01 Morning Rain.mp3", "rain")).toBe("Rain");
    expect(marked("０１ Ｒａｉｎ.mp3", "01 rain")).toBe("０１ Ｒａｉｎ");
    expect(marked("01 rain.mp3", "ＲＡＩＮ")).toBe("rain");
    expect(marked("ｶﾞﾗｽの雨.mp3", "ガラス")).toBe("ｶﾞﾗｽ");
    expect(marked("か\u3099らすの雨.mp3", "がらす")).toBe("か\u3099らす");
    expect(marked("track ㌔ end.mp3", "end")).toBe("end");
  });

  it("finds nothing without a search or a match", () => {
    expect(marked("rain.mp3", "")).toBeNull();
    expect(marked("rain.mp3", "river")).toBeNull();
  });
});

it("finds tracks by their own name and by the folders below the one all is in", () => {
  const paths = ["Work/Rain/wav/1.wav", "Work/Rain/2.mp3", "Work/dry/rain.mp3", "Work/dry/3.mp3"];
  const found = (key: string, root = "Work") => [...tracksFound(paths, root, key)];
  expect(found("rain")).toEqual(paths.slice(0, 3));
  expect(found("wav")).toEqual(["Work/Rain/wav/1.wav"]);
  expect(found("work")).toEqual([]);
  expect(found("work", "")).toEqual(paths);
  expect(found("rain/")).toEqual([]);
});

it("keeps the tracks found with what they are in, and counts them anew", () => {
  const folder = (key: string, level: number) => ({ key, level, position: 9, siblings: 9, kind: "folder" }) as AudioFilesRow;
  const file = (key: string, level: number) =>
    ({ key, level, position: 9, siblings: 9, kind: "file", file: { path: key } }) as AudioFilesRow;
  const rows = [
    folder("a", 1), folder("a/x", 2), file("a/x/1", 3), file("a/x/2", 3), folder("a/y", 2), file("a/y/1", 3), file("a/1", 2),
    folder("b", 1), file("b/1", 2), folder("c", 1), file("c/1", 2), file("1", 1),
  ];
  const kept = (...found: string[]) =>
    rowsFound(rows, new Set(found)).map(({ key, position, siblings }) => `${key} ${position}/${siblings}`);
  expect(kept("a/x/2", "a/1", "c/1", "1")).toEqual([
    "a 1/3", "a/x 1/2", "a/x/2 1/1", "a/1 2/2", "c 2/3", "c/1 1/1", "1 3/3",
  ]);
  expect(kept("a/x/1", "a/x/2", "a/y/1")).toEqual(["a 1/1", "a/x 1/2", "a/x/1 1/2", "a/x/2 2/2", "a/y 2/2", "a/y/1 1/1"]);
  expect(kept()).toEqual([]);
});
