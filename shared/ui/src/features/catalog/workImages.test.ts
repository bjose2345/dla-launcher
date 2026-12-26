import { describe, expect, it } from "vitest";

import { storeThumbnailsFirst } from "./workImages";

const picture = (name: string) => `https://images.example.test/works/RJ09000001/thumbs/${name}`;
const cover = picture("RJ09000001_img_main_240x240.webp");
const largerCover = picture("RJ09000001_img_main_360x360.webp");
const plain = picture("RJ09000001_img_sam.webp");
const double = picture("RJ09000001_img_sam@2x.webp");
const triple = picture("RJ09000001_img_sam@3x.webp");

describe("storeThumbnailsFirst", () => {
  it("puts the @2x thumbnail first, then the plain one, then the larger ones, then the covers", () => {
    const urls = [cover, largerCover, double, triple, plain];
    expect(storeThumbnailsFirst(urls)).toEqual([double, plain, triple, cover, largerCover]);
    expect(urls[0]).toBe(cover);
  });

  it("keeps the catalog's order among two addresses of one size, whatever the file type", () => {
    const jpeg = picture("RJ09000001_img_sam.jpg");
    const mirror = "https://mirror.example.test/RJ09000001_img_sam.webp";
    expect(storeThumbnailsFirst([cover, jpeg, plain, mirror])).toEqual([jpeg, plain, mirror, cover]);
  });

  it("puts a resized thumbnail behind the plain one", () => {
    const resized = picture("RJ09000001_img_sam_360x360.webp");
    expect(storeThumbnailsFirst([cover, resized, plain])).toEqual([plain, resized, cover]);
  });

  it("leaves a list without a store thumbnail as it is, the store's empty picture too", () => {
    const empty = "https://images.example.test/images/web/no_img_sam.gif";
    expect(storeThumbnailsFirst([cover, largerCover, empty])).toEqual([cover, largerCover, empty]);
    expect(storeThumbnailsFirst([])).toEqual([]);
  });

  it("reads the addresses of the launcher's cover cache too", () => {
    const cached = (url: string) => `http://dla-cover.localhost/${encodeURIComponent(url)}`;
    const empty = "https://images.example.test/images/web/no_img_sam.gif";
    expect(storeThumbnailsFirst([cover, empty, triple, plain, double].map(cached)))
      .toEqual([double, plain, triple, cover, empty].map(cached));
  });
});
