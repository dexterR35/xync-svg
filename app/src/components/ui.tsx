import type { JSX } from "@solidjs/web";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { commands, errText } from "../lib/api";
import { engine, job, modelsStatus, refresh } from "../lib/store";
import { Icon, type IconName } from "./Icon";

/* The building blocks of every page, after ZER0's components/ui (SettingsGroup, SettingContainer,
   ToggleSwitch, Button): a titled box of rows, each row a title, a description and a control. */

export function PageHead(props: { title: string; desc?: string; children?: JSX.Element }): JSX.Element {
  return (
    <header class="page-head">
      <div>
        <h1>{props.title}</h1>
        <Show when={props.desc}>
          <p>{props.desc}</p>
        </Show>
      </div>
      <div class="row">{props.children}</div>
    </header>
  );
}

export function Group(props: { title: string; aside?: JSX.Element; children: JSX.Element }): JSX.Element {
  return (
    <section class="group">
      <div class="group-head">
        <h2>{props.title}</h2>
        <div class="aside">{props.aside}</div>
      </div>
      <div class="box">{props.children}</div>
    </section>
  );
}

/** Hover/focus info bubble explaining an option in plain language (what it does, speed/quality
 * trade-offs, and its default). Pure CSS popover — zero timers, keyboard-accessible. */
export function InfoTip(props: { text: string; defaultValue?: string; align?: "left" | "right" }): JSX.Element {
  return (
    <span class={["info-tip", props.align === "right" ? "align-right" : "align-left"]}>
      <button type="button" class="info-trigger" aria-label={`About this option: ${props.text}`}>
        i
      </button>
      <span class="info-bubble" role="tooltip">
        <span class="info-body">{props.text}</span>
        <Show when={props.defaultValue}>
          <span class="info-def">Default: {props.defaultValue}</span>
        </Show>
      </span>
    </span>
  );
}

export function Setting(props: {
  title: JSX.Element;
  desc?: JSX.Element;
  info?: string;
  infoDefault?: string;
  infoAlign?: "left" | "right";
  sub?: boolean;
  children?: JSX.Element;
  disabled?: boolean;
  compact?: boolean;
}): JSX.Element {
  return (
    <div class={["setting", { disabled: props.disabled, compact: props.compact, sub: props.sub }]}>
      <div class="what">
        <div class="title">
          <span>{props.title}</span>
          <Show when={props.info}>
            {(tip) => <InfoTip text={tip()} defaultValue={props.infoDefault} align={props.infoAlign} />}
          </Show>
        </div>
        <Show when={props.desc}>
          <div class="desc">{props.desc}</div>
        </Show>
      </div>
      <div class="control">{props.children}</div>
    </div>
  );
}

export function Toggle(props: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }): JSX.Element {
  return (
    <label class="switch">
      <input
        type="checkbox"
        role="switch"
        aria-label={props.label}
        checked={props.checked}
        disabled={props.disabled}
        onChange={(e) => props.onChange(e.currentTarget.checked)}
      />
      <span class="track" />
    </label>
  );
}

export function Seg<T extends string>(props: {
  value: T;
  options: readonly { value: T; label: string; title?: string }[];
  onChange: (v: T) => void;
  label: string;
  disabled?: boolean;
}): JSX.Element {
  return (
    <div class="seg" role="group" aria-label={props.label}>
      <For each={props.options}>
        {(o) => (
          <button
            type="button"
            title={o.title}
            disabled={props.disabled}
            aria-pressed={props.value === o.value ? "true" : "false"}
            onClick={() => props.onChange(o.value)}
          >
            {o.label}
          </button>
        )}
      </For>
    </div>
  );
}

export function Progress(props: { value?: number | null; max?: number }): JSX.Element {
  const pct = () => (props.value == null ? null : Math.max(0, Math.min(100, (props.value / (props.max || 1)) * 100)));
  return (
    <div class={["progress", { indeterminate: pct() == null }]} role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct() ?? undefined}>
      <i style={{ width: `${pct() ?? 30}%` }} />
    </div>
  );
}

export function Callout(props: { kind?: "info" | "warn" | "error"; children: JSX.Element; action?: JSX.Element }): JSX.Element {
  return (
    <div class={["callout", props.kind === "warn" ? "warn" : props.kind === "error" ? "error" : undefined]}>
      <div class="what">{props.children}</div>
      {props.action}
    </div>
  );
}

/** An action button that asks once, inline (no dialog): the first click arms it for a few
 * seconds, the second one acts. Defaults to a destructive delete style (`trash` + `danger`), or
 * accepts a custom icon/tone (e.g. `icon="rollback"` with `tone="default"` for Roll back). */
export function ConfirmButton(props: {
  label: string;
  confirm: string;
  onConfirm: () => void;
  disabled?: boolean;
  icon?: IconName;
  tone?: "danger" | "default";
}): JSX.Element {
  const [armed, setArmed] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const disarm = () => {
    clearTimeout(timer);
    timer = undefined;
    setArmed(false);
  };
  onCleanup(disarm);
  const click = () => {
    if (!armed()) {
      setArmed(true);
      clearTimeout(timer);
      timer = setTimeout(disarm, 4000);
      return;
    }
    disarm();
    props.onConfirm();
  };
  const baseIcon = (): IconName => props.icon ?? "trash";
  const isDanger = () => (props.tone ?? "danger") === "danger";
  return (
    <button
      class={["btn sm", { danger: isDanger(), "warn-confirm": !isDanger(), armed: armed() }]}
      disabled={props.disabled}
      onClick={click}
      onBlur={disarm}
    >
      <Icon name={armed() ? "alert" : baseIcon()} size={13} /> {armed() ? props.confirm : props.label}
    </button>
  );
}

/** A model server's state as a dot: ready, starting (pulsing) or stopped. */
export function ServerDot(props: { state?: string }): JSX.Element {
  return <span class={["dot", { ok: props.state === "ready", accent: props.state === "starting", live: props.state === "starting" }]} />;
}

/** The engine or models folder: where it is, Change and Open (the one control for each folder,
 * on its own page). */
export function FolderSetting(props: { kind: "engine" | "models"; title: string; desc?: string }): JSX.Element {
  const current = () => (props.kind === "engine" ? engine()?.folder : modelsStatus()?.folder) ?? "";
  const busy = () => !!job()?.running;
  const [message, setMessage] = createSignal("");
  const choose = async () => {
    const p = await commands.pickFolder(props.title);
    if (!p || p === current()) return;
    try {
      await commands.setFolder(props.kind, p);
      setMessage("");
    } catch (e) {
      setMessage(errText(e));
    }
    void refresh();
  };
  return (
    <>
      <Setting
        title={props.title}
        desc={
          <>
            <Show when={props.desc}>
              <div>{props.desc}</div>
            </Show>
            <div class="path">{current() || "Not selected yet"}</div>
          </>
        }
      >
        <button class={["btn sm", { primary: !current() }]} disabled={busy()} onClick={choose}>
          {current() ? "Change..." : "Choose..."}
        </button>
        <Show when={current()}>
          <button class="btn sm icon ghost" title="Open folder" onClick={() => void commands.openPath(current())}>
            <Icon name="external" size={14} />
          </button>
        </Show>
      </Setting>
      <Show when={message()}>
        <div class="setting compact">
          <span class="small muted">{message()}</span>
        </div>
      </Show>
    </>
  );
}
