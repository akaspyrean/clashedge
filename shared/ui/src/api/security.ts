import { invoke } from "@tauri-apps/api/core";

export type ProtectionState = "enforced" | "disabled" | "unavailable";

export interface ProtectionStatus {
  desired: boolean;
  enforced: boolean;
  state: ProtectionState;
  mechanism: string;
  reason?: string | null;
}

export interface SecurityStatus {
  killSwitch: ProtectionStatus;
  dnsLeakPrevention: ProtectionStatus;
  ipv6Protection: ProtectionStatus;
}

export const securityApi = {
  getStatus: () => invoke<SecurityStatus>("get_security_status"),
};
