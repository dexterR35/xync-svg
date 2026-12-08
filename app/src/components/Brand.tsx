import type { JSX } from "@solidjs/web";
import mark from "../../design/xync.svg";

export function BrandMark(props: { size?: number; title?: string }): JSX.Element {
  return <img src={mark} width={props.size ?? 28} height={props.size ?? 28} alt={props.title ?? ""} />;
}

export function Lockup(props: { size?: number }): JSX.Element {
  return (
    <span class="lockup" style={{ display: "inline-flex", "align-items": "center", gap: "8px" }}>
      <BrandMark size={props.size} title="xync-svg" />
      <span style={{ font: "700 13px/1 var(--font-ui)", "letter-spacing": "0.14em" }}>xync-svg</span>
    </span>
  );
}
