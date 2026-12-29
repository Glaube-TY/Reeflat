import {expandedHex} from "./control-colors";
import rules from "./kestrel-rules.json";
import { icons } from "./icons";
import { dark, light } from "./kestrel";
import { preferredLanguage, type LanguagePreference } from "./language";

export type Mode = "system" | "light" | "dark";
export const effectiveMode=(mode:Mode,system:"light"|"dark")=>mode==="system"?system:mode;
type Token = keyof typeof light;
type Icon = keyof typeof icons;
export type IconAsset = (typeof icons)[Icon];
export interface ThemePackage {
  key: string;
  context?: string;
  installationId: string;
  revision: string;
  installed: boolean;
  enabled: boolean;
  registered: boolean;
  issue?: string;
  available?: boolean;
  load(mode?:Mode, system?:"light"|"dark", current?:()=>boolean, revoke?:()=>void): Promise<{ style?: Partial<Record<Token,string>>; icons?: Partial<Record<Icon,IconAsset>> }>;
}
export const defaultTheme = "reeflat-default";
export const builtinTheme = { key: "kestrel-web", minAppVersion: "0.0.1" } as const;
const expressionLimit = 2048;
const expansionLimit = 256 * 1024;
const dependencyLimit = 32;
const variable = /var\(--rf-([\w-]+)\)/g;

function color(value: number) {
  if (!Number.isFinite(value) || value < 0 || value > 255) throw Error("invalid_theme_color");
  return Math.round(value).toString(16).padStart(2,"0");
}

function resolveValue(key: Token, expression: string, original: string) {
  const result = expression
    .replace(/calc\(([\d.]+)px ([+*/]) ([\d.]+)(px)?\)/g, (_,first:string,op:string,second:string,unit:string) => {
      if ((op === "+") !== !!unit) throw Error("invalid_theme_unit");
      return String(op === "+" ? +first + +second : op === "*" ? +first * +second : +first / +second) + "px";
    })
    .replace(/rgb\((\d+) (\d+) (\d+) \/ ([\d.]+)%\)/g, (_,r:string,g:string,b:string,a:string) => "#" + color(+r) + color(+g) + color(+b) + color(+a*255/100))
    .replace(/color-mix\(in srgb,(#[0-9a-fA-F]+) (\d+)%,transparent\)/g, (_,rgb:string,a:string) => {
      const hex=expandedHex(rgb);
      if(!hex||+a>100)throw Error("invalid_theme_color");
      return hex.slice(0,7)+color(+a*parseInt(hex.slice(7)||"ff",16)/100);
    });
  if (/Infinity|NaN|[{};\\@\x00-\x1f]/.test(result)) throw Error("invalid_theme_expression");
  if (/[()]/.test(result) && !/^(?:min|cubic-bezier)\([0-9., \-a-z%]+\)$/.test(result)) throw Error("invalid_theme_function");
  if (original.startsWith("#") && !/^#(?:[\da-fA-F]{3,4}|[\da-fA-F]{6}|[\da-fA-F]{8})$/.test(result)) throw Error("invalid_theme_color");
  const dimension = /^(-?(?:\d*\.)?\d+)(px|em|rem|dvh|ms|%)?$/;
  const unit = dimension.exec(original);
  if (unit) {
    const value = dimension.exec(result);
    if (!value || value[2] !== unit[2] || !Number.isFinite(+value[1])) throw Error("invalid_theme_unit");
    if (key === "disabled-opacity" && (+value[1] < 0 || +value[1] > 1)) throw Error("invalid_theme_opacity");
  }
  return result;
}

export function resolveTokens(mode: Mode, system: "light" | "dark", overrides: Partial<Record<Token,string>> = {}) {
  const defaults = effectiveMode(mode,system) === "dark" ? dark : light;
  const tokens: Record<Token,string> = {...defaults};
  if (!Object.keys(overrides).length) return tokens;
  const inputs = new Map<Token,string>();
  for (const rule of rules) {
    if (rule.media && rule.media !== system) continue;
    if (rule.selector === ":where(:root[data-rf-mode=dark])" && mode !== "dark") continue;
    if (rule.selector === ":where(:root:not([data-rf-mode=light]))" && mode === "light") continue;
    for (const [name,expression] of rule.declarations) inputs.set(name as Token,expression);
  }
  const remaining = new Map<Token,number>();
  const dependents = new Map<Token,Token[]>();
  const ready: Token[] = [];
  for (const [key,original] of inputs) {
    const override = Object.hasOwn(overrides,key) ? overrides[key] : undefined;
    const expression = typeof override === "string" && override.length > 0 && override.length <= expressionLimit ? override : original;
    inputs.set(key,expression);
    const references = new Set(Array.from(expression.matchAll(variable),match => match[1] as Token));
    remaining.set(key,references.size);
    if (!references.size) ready.push(key);
    for (const reference of references) {
      if (!dependents.has(reference)) dependents.set(reference,[]);
      dependents.get(reference)!.push(key);
    }
  }
  const depth = new Map<Token,number>();
  let budget = expansionLimit;
  for (const key of ready) {
    const expression = inputs.get(key)!;
    let length = expression.length;
    let height = 1;
    try {
      const expanded = expression.replace(variable, (match,dependency:Token) => {
        height = Math.max(height,1 + depth.get(dependency)!);
        const value = tokens[dependency];
        length += value.length - match.length;
        if (height > dependencyLimit || length > expressionLimit) throw Error("appearance_budget");
        return value;
      });
      budget -= expanded.length;
      if (budget < 0) return {...defaults};
      tokens[key] = resolveValue(key,expanded,defaults[key]);
    } catch {
      continue;
    }
    depth.set(key,height);
    for (const child of dependents.get(key) ?? []) {
      const count = remaining.get(child)! - 1;
      remaining.set(child,count);
      if (count === 0) ready.push(child);
    }
  }
  return tokens;
}

export function themeSession(publish: (snapshot: ReturnType<typeof compose>) => void) {
  let epoch = 0, identity = "";
  let valid: (() => boolean) | undefined;
  return async (selected:string, packages: readonly ThemePackage[], mode:Mode, system:"light"|"dark", safeMode:boolean, current:()=>boolean=()=>true) => {
    const theme = selected !== defaultTheme && !safeMode ? packages.find(row => row.key === selected && row.installed && row.enabled && row.registered && row.available !== false && !row.issue) : undefined;
    const scheme = effectiveMode(mode,system);
    const next = JSON.stringify([selected,theme?.context,theme?.installationId,theme?.revision,mode,scheme,safeMode]);
    if (!current() || (next === identity && valid?.())) return;
    identity = next;
    const revision = ++epoch;
    const active = () => revision === epoch && current();
    valid = active;
    const revoke = () => {
      if (!active()) return;
      epoch++;
      identity = "";
      valid = undefined;
      publish(compose(selected,mode,system));
    };
    try {
      const assets = theme ? await theme.load(mode,scheme,active,revoke) : undefined;
      if (active()) publish(compose(selected,mode,system,theme,assets));
    } catch {
      revoke();
    } finally {
      if (revision === epoch && !current()) valid = undefined;
    }
  };
}

function compose(selected:string, mode:Mode, system:"light"|"dark", current?:ThemePackage, assets?:Awaited<ReturnType<ThemePackage["load"]>>) {
  const semantic = { ...icons };
  const overrides = assets?.icons;
  if (overrides) {
    for (const key of Object.keys(overrides) as Icon[]) {
      if (!Object.hasOwn(icons,key)) continue;
      Object.defineProperty(semantic,key,{enumerable:true,get(){
        const candidate=overrides[key];
        return candidate?.url ? candidate : icons[key];
      }});
    }
  }
  return { selected, resolved: current?.key ?? builtinTheme.key, installation: current?.installationId, revision: current?.revision, tokens: resolveTokens(mode,system,assets?.style), icons: semantic };
}

export interface PreferenceStore {
  read(scope:string, key:string): Promise<string | undefined>;
  write(scope:string, key:string, value:string): Promise<void>;
}
export async function appearancePreferences(store:PreferenceStore, source:string, locales:readonly string[]) {
  const key = (await store.read("shared","globalThemeKey")) ?? defaultTheme;
  const mode = await store.read(source,"reeflat.appearanceMode");
  const preference = await store.read(source,"language");
  return { key, mode:mode === "dark" || mode === "light" ? mode : "system" as Mode,
    language: preferredLanguage(preference === "zh" || preference === "en" ? preference : "system" as LanguagePreference,locales) };
}
