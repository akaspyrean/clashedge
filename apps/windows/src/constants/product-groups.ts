// AUTO-GENERATED — do not edit.
// Source: shared/product.json  ·  Generator: scripts/product/build.mjs  ·  Run: npm run product (apps/windows)

export type SemanticGroupId =
  | "manual"
  | "auto"
  | "ai"
  | "media"
  | "proxy"
  | "global";
export const GROUP_NAME_TO_ID: Readonly<Record<string, SemanticGroupId>> = {
  "GLOBAL": "global",
  "扶梯出行": "proxy",
  "人工智能": "ai",
  "影音视听": "media",
  "人工优选": "manual",
  "自动优选": "auto"
};

export const GROUP_ID_TO_NAME: Readonly<Record<SemanticGroupId, string>> = {
  "global": "GLOBAL",
  "proxy": "扶梯出行",
  "ai": "人工智能",
  "media": "影音视听",
  "manual": "人工优选",
  "auto": "自动优选"
};

export const GROUP_ORDER: readonly SemanticGroupId[] = ["proxy","ai","media","auto","manual"] as const;
