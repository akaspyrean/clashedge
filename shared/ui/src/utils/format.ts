
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  const value = bytes / Math.pow(1024, i);
  const digits = i === 0 ? 0 : value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${value.toFixed(digits)} ${units[i]}`;
}

export interface SubscriptionTraffic {
  has_traffic: boolean;
  used: number;
  total: number;
  expire?: number;
}

export function parseUserinfo(info?: string | null): SubscriptionTraffic | null {
  if (!info) return null;
  const m: Record<string, number> = {};
  for (const part of info.split(";")) {
    const [k, v] = part.split("=");
    if (!k || v === undefined) continue;
    const n = Number(v.trim());
    if (Number.isFinite(n)) m[k.trim().toLowerCase()] = n;
  }
  const hasTraffic = "total" in m || "upload" in m || "download" in m;
  if (!hasTraffic && !("expire" in m)) return null;
  return {
    has_traffic: hasTraffic,
    used: (m.upload ?? 0) + (m.download ?? 0),
    total: m.total ?? 0,
    expire: "expire" in m ? m.expire : undefined,
  };
}

function isValidIpv4Address(entry: string): boolean {
  const parts = entry.split(".");
  return (
    parts.length === 4 &&
    parts.every(
      (part) =>
        /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255,
    )
  );
}

function isValidIpv6Address(entry: string): boolean {
  if (!entry.includes(":") || !/^[0-9a-fA-F:.]+$/.test(entry)) return false;
  try {
    new URL(`http://[${entry}]/`);
    return true;
  } catch {
    return false;
  }
}

export function isValidCidr(entry: string): boolean {
  const trimmed = entry.trim();
  if (!trimmed) return false;
  const pieces = trimmed.split("/");
  if (pieces.length > 2) return false;
  const [address, prefix] = pieces;
  if (isValidIpv4Address(address)) {
    return prefix === undefined || (/^\d{1,2}$/.test(prefix) && Number(prefix) <= 32);
  }
  if (isValidIpv6Address(address)) {
    return prefix === undefined || (/^\d{1,3}$/.test(prefix) && Number(prefix) <= 128);
  }
  return false;
}

export function formatRate(bytesPerSecond: number): string {
  return `${formatBytes(bytesPerSecond)}/s`;
}

export function splitRate(bytesPerSecond: number): [string, string] {
  const [value, unit] = formatBytes(bytesPerSecond).split(" ");
  return [value, `${unit}/s`];
}

export function formatAppVersion(version: string): string {
  if (!version) return "";
  if (version === "dev") return "dev";
  return /^v/i.test(version) ? version : `v${version}`;
}

const URL_MASK = "••••••••";

function isTokenLikeSegment(seg: string): boolean {
  return seg.length >= 8 && /^[A-Za-z0-9_-]+$/.test(seg) && /\d/.test(seg);
}

export function maskUrl(url: string): string {
  try {
    const u = new URL(url);
    let pathname = u.pathname;
    try {
      pathname = decodeURIComponent(pathname);
    } catch {
    }
    let path = "";
    if (pathname !== "/" && pathname !== "") {
      const segs = pathname.replace(/^\/+/, "").split("/");
      for (let i = 0; i < segs.length; i++) {
        if (isTokenLikeSegment(segs[i])) segs[i] = URL_MASK;
      }
      path = `/${segs.join("/")}`;
    }
    const query = u.search ? `?${[...u.searchParams.keys()].map((k) => `${k}=${URL_MASK}`).join("&")}` : "";
    return `${u.protocol}//${u.host}${path}${query}`;
  } catch {
    return "…";
  }
}

export function maskUrlsInText(text: string): string {
  return text.replace(/https?:\/\/[^\s]+/g, (u) => maskUrl(u));
}

const REGION_FLAGS: Record<string, string> = {
  香港: "🇭🇰",
  日本: "🇯🇵",
  美国: "🇺🇸",
  新加坡: "🇸🇬",
  台湾: "🇹🇼",
  英国: "🇬🇧",
  德国: "🇩🇪",
  韩国: "🇰🇷",
  荷兰: "🇳🇱",
  加拿大: "🇨🇦",
  澳大利亚: "🇦🇺",
  法国: "🇫🇷",
  俄罗斯: "🇷🇺",
  土耳其: "🇹🇷",
  印度: "🇮🇳",
  巴西: "🇧🇷",
  阿根廷: "🇦🇷",
  马来西亚: "🇲🇾",
  泰国: "🇹🇭",
  越南: "🇻🇳",
  菲律宾: "🇵🇭",
  印度尼西亚: "🇮🇩",
};

const REGION_CODES: Record<string, string> = {
  香港: "HK",
  日本: "JP",
  美国: "US",
  新加坡: "SG",
  台湾: "TW",
  英国: "GB",
  德国: "DE",
  韩国: "KR",
  荷兰: "NL",
  加拿大: "CA",
  澳大利亚: "AU",
  法国: "FR",
  俄罗斯: "RU",
  土耳其: "TR",
  印度: "IN",
  巴西: "BR",
  阿根廷: "AR",
  马来西亚: "MY",
  泰国: "TH",
  越南: "VN",
  菲律宾: "PH",
  印度尼西亚: "ID",
};

export function getRegionFlag(region?: string | null): string | undefined {
  if (!region) return undefined;
  for (const [key, flag] of Object.entries(REGION_FLAGS)) {
    if (region.includes(key)) return flag;
  }
  return undefined;
}

export function getRegionCode(region?: string | null): string | undefined {
  if (!region) return undefined;
  for (const [key, code] of Object.entries(REGION_CODES)) {
    if (region.includes(key)) return code;
  }
  return undefined;
}

export function formatNodeDisplay(rawName: string, region?: string | null): {
  displayName: string;
  flag?: string;
  regionCode?: string;
  cleanName: string;
} {
  const flag = getRegionFlag(region);
  const regionCode = getRegionCode(region);

  let clean = rawName.replace(/:\d+$/, "").trim();

  clean = clean.replace(/^[A-Za-z0-9_.-]+@/, "").trim();

  clean = clean.replace(/\.(portablesub[a-z0-9_-]*|sub|node|server|v2ray|shadowsocks|vpn)\.[a-zA-Z0-9.-]+$/i, "");
  clean = clean.replace(/\.[a-zA-Z0-9_-]+\.(com|net|org|xyz|top|io|me|info|vip|club|co|cc)$/i, "");
  const afterTldStrip = clean.replace(/\.(com|net|org|xyz|top|io|me|info|vip|club|co|cc)$/i, "");
  if (afterTldStrip.length >= 2) clean = afterTldStrip;

  clean = clean.replace(/^\[[^\]]+\]/, "").trim();
  clean = clean.replace(/^【[^】]+】/, "").trim();

  if (!clean) clean = rawName;

  let displayName = clean;
  if (region && !clean.includes(region)) {
    displayName = `${region} · ${clean}`;
  }

  return {
    displayName,
    flag,
    regionCode,
    cleanName: clean,
  };
}
