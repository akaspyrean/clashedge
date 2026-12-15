<!-- src/components/ui/CeSparkline.vue - 杩蜂綘娴侀噺鏇茬嚎锛堥椤碉級銆?     涓嬭浇 + 涓婁紶涓ゆ潯绾垮叡鐢ㄥ悓涓€绾佃酱锛涙渶鏂扮偣鍦ㄦ渶鍙炽€傜函瑁呴グ鎬у浘褰紝璇诲睆鐢?label 姒傛嫭銆?-->
<script setup lang="ts">
import { computed } from "vue";

const props = withDefaults(
  defineProps<{ down: number[]; up: number[]; label: string; window?: number }>(),
  { window: 60 },
);

const W = 300;
const H = 56;
const PAD = 3;

const max = computed(() => Math.max(1, ...props.down, ...props.up));

function points(series: number[]): string {
  const n = series.length;
  if (n === 0) return "";
  const offset = props.window - n;
  return series
    .map((v, i) => {
      const x = ((i + offset) / (props.window - 1)) * W;
      const y = H - PAD - (v / max.value) * (H - PAD * 2);
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}

const downPoints = computed(() => points(props.down));
const upPoints = computed(() => points(props.up));
const areaPoints = computed(() => {
  const n = props.down.length;
  if (n === 0) return "";
  const x0 = ((props.window - n) / (props.window - 1)) * W;
  return `${x0.toFixed(1)},${H} ${downPoints.value} ${W},${H}`;
});
</script>

<template>
  <svg
    class="ce-spark"
    :viewBox="`0 0 ${W} ${H}`"
    preserveAspectRatio="none"
    role="img"
    :aria-label="label"
  >
    <polygon v-if="areaPoints" class="ce-spark__area" :points="areaPoints" />
    <polyline v-if="downPoints" class="ce-spark__down" :points="downPoints" />
    <polyline v-if="upPoints" class="ce-spark__up" :points="upPoints" />
  </svg>
</template>

<style scoped>
.ce-spark {
  display: block;
  width: 100%;
  height: 56px;
}

.ce-spark__down,
.ce-spark__up {
  fill: none;
  stroke-width: 2;
  stroke-linejoin: round;
  stroke-linecap: round;
  vector-effect: non-scaling-stroke;
}

.ce-spark__down {
  stroke: var(--ce-chart-down);
}

.ce-spark__up {
  stroke: var(--ce-chart-up);
}

.ce-spark__area {
  fill: var(--ce-chart-down);
  opacity: 0.07;
}
</style>
