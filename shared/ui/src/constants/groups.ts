
export type { SemanticGroupId } from "./product-groups";
export { GROUP_NAME_TO_ID, GROUP_ID_TO_NAME, GROUP_ORDER } from "./product-groups";

import { GROUP_NAME_TO_ID, GROUP_ORDER } from "./product-groups";

export function resolveGroupId(name: string): string {
  return (GROUP_NAME_TO_ID as Record<string, string | undefined>)[name] ?? name;
}

export function sortRuleGroups<T extends { name: string }>(groups: readonly T[]): T[] {
  const rank = new Map<string, number>(GROUP_ORDER.map((id, i) => [id as string, i]));
  return groups
    .filter((g) => rank.has(resolveGroupId(g.name)))
    .sort((a, b) => (rank.get(resolveGroupId(a.name)) ?? 0) - (rank.get(resolveGroupId(b.name)) ?? 0));
}
