<script lang="ts">
  import type { Card } from "../api";
  import { link } from "../nav.svelte";
  import { ago } from "../time";
  import GitCounts from "./GitCounts.svelte";
  import Mark from "./Mark.svelte";
  import PortButton from "./PortButton.svelte";
  import PrBadge from "./PrBadge.svelte";

  let { card, loud = false }: { card: Card; loud?: boolean } = $props();

  // A card is its tree's row in the terminal's list: a mark and the task in
  // words, and a second line only while it needs you.
  let row = $derived(card.row);
  let href = $derived(`/trees/${encodeURIComponent(card.tree)}`);
</script>

{#if loud}
  <div class="card loud">
    <a class="open" {href} onclick={link} aria-label="tree {card.tree}">
      <div class="top">
        <Mark mark={row.mark} />
        <span class="tree loud-tree mono">{card.tree}</span>
        <span class="title">{row.task}</span>
        {#if card.pr}<PrBadge pr={card.pr} />{/if}
        {#if row.line}<p class="question {row.mark}">{row.line}</p>{/if}
      </div>
    </a>
    <div class="meta">
      <GitCounts git={card.git} />
      {#each card.ports as port (port)}<PortButton {port} />{/each}
      {#if card.active_ago !== null}<span class="when">{ago(card.active_ago)}</span>{/if}
      <span class="answer" aria-hidden="true">{row.mark === "asks" ? "Answer" : "Open"} ›</span>
    </div>
  </div>
{:else}
  <div class="card quiet">
    <a class="open" {href} onclick={link} aria-label="tree {card.tree}">
      <div class="top">
        <Mark mark={row.mark} />
        <span class="tree mono">{card.tree}</span>
        <span class="title">{row.task}</span>
        {#if row.line}<p class="line {row.mark}">{row.line}</p>{/if}
      </div>
    </a>
    {#if card.active_ago !== null}<span class="when side">{ago(card.active_ago)}</span>{/if}
    <div class="meta side">
      <GitCounts git={card.git} />
      {#each card.ports as port (port)}<PortButton {port} />{/each}
      {#if card.pr}<PrBadge pr={card.pr} />{/if}
    </div>
  </div>
{/if}

<style>
  .card {
    position: relative;
    padding: 13px 14px;
    min-width: 0;
  }
  .card:has(.open:active) {
    background: var(--bg-high);
  }
  .open {
    color: inherit;
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  /* The whole card opens its tree, but for the ports on it. */
  .open::after {
    content: "";
    position: absolute;
    inset: 0;
  }
  /* A quiet card is two lines: what it is and what it says on the left,
     when and what it serves on the right. */
  .quiet {
    display: grid;
    grid-template-columns: minmax(0, 1fr) fit-content(55%);
    column-gap: 10px;
  }
  .quiet .open {
    grid-column: 1;
    grid-row: 1 / 3;
  }
  .side {
    grid-column: 2;
    justify-self: end;
  }
  .when.side {
    grid-row: 1;
    align-self: center;
  }
  .meta.side {
    grid-row: 2;
    align-self: end;
    justify-content: flex-end;
  }
  .loud {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 14px;
    border-radius: 16px;
    background: var(--yellow-bg);
    border: 1px solid var(--yellow);
  }
  .loud .open {
    gap: 10px;
  }
  /* The mark, the number and the task, with the second line under the
     task, as the terminal's row has it. */
  .top {
    display: grid;
    grid-template-columns: auto auto minmax(0, 1fr) auto;
    align-items: center;
    column-gap: 8px;
    row-gap: 4px;
    min-width: 0;
  }
  .loud .top {
    row-gap: 10px;
  }
  .tree {
    flex: none;
    font-size: 14px;
    color: var(--muted);
  }
  .loud-tree {
    font-weight: 700;
    color: var(--fg-strong);
  }
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 15px;
    font-weight: 500;
    color: var(--fg-strong);
  }
  /* The whole question, so its choice is never cut off. */
  .question {
    grid-column: 3 / -1;
    margin: 0;
    font-size: 15px;
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  /* The second line, under the task, in the colour of its mark. */
  .line {
    grid-column: 3 / -1;
    margin: 0;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .asks {
    color: var(--yellow);
  }
  .failed {
    color: var(--red);
  }
  .ready {
    color: var(--green);
  }
  /* On a loud card's yellow, a question reads in the card's own colour. */
  .question.asks {
    color: var(--fg-strong);
  }
  /* A tree serving many ports wraps them rather than running off the card. */
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--muted);
  }
  .meta :global(.port) {
    z-index: 1;
  }
  .when {
    flex: none;
    font-size: 12px;
    color: var(--muted);
  }
  .answer {
    margin-left: auto;
    font-size: 13px;
    font-weight: 600;
    color: var(--yellow);
  }
</style>
