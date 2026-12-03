// src/constants/groups.ts - 内置代理组的语义 ID 映射层（纯逻辑层）
//
// 组名 ↔ 语义 ID 的映射表由 shared/product.json 单一来源生成（product-groups.ts，
// `npm run product` 重新生成，CI 校验 drift）。本文件只保留派生逻辑：
// resolveGroupId / sortRuleGroups —— 便于单测与复用，不承载任何名字字面量。

export type { SemanticGroupId } from "./product-groups";
export { GROUP_NAME_TO_ID, GROUP_ID_TO_NAME, GROUP_ORDER } from "./product-groups";

import { GROUP_NAME_TO_ID, GROUP_ORDER } from "./product-groups";

/** 组名解析为语义 ID；未知名（自定义订阅组等）回退返回原名。 */
export function resolveGroupId(name: string): string {
  return (GROUP_NAME_TO_ID as Record<string, string | undefined>)[name] ?? name;
}

/** 规则模式左栏的规范平铺排序：扶梯出行 → 人工智能 → 影音视听 → 自动优选 → 人工优选。
 *  规则模式左栏只展示内置五组（GLOBAL 按模式联动隐藏，动态区域组与订阅自定义组不进列表）。
 *  按规范顺序排序；返回新数组，不改入参。 */
export function sortRuleGroups<T extends { name: string }>(groups: readonly T[]): T[] {
  const rank = new Map<string, number>(GROUP_ORDER.map((id, i) => [id as string, i]));
  return groups
    .filter((g) => rank.has(resolveGroupId(g.name)))
    .sort((a, b) => (rank.get(resolveGroupId(a.name)) ?? 0) - (rank.get(resolveGroupId(b.name)) ?? 0));
}
