<script lang="ts">
  interface Props {
    label: string;
    phase: number;
  }
  const { label, phase }: Props = $props();
</script>

<div class="card box">
  <h2>{label}</h2>
  <p>This view lands in phase {phase} of the build plan.</p>
  <p class="dim">The core live monitor is running — check the Dashboard.</p>
</div>

<style>
  .box {
    max-width: 460px;
    margin: 60px auto;
    padding: 28px;
    text-align: center;
  }
  h2 {
    margin: 0 0 10px;
  }
  p {
    margin: 6px 0;
  }
  .dim {
    color: var(--text-dim);
  }
</style>
