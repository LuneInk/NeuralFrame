import { useMemo } from "react";
import { t, tWithLiterals, useLanguage } from "./i18n";
import { GlassSelect } from "@/components/liquid-glass/glass-select";

const noDisabledValues: string[] = [];

export function Select({
  label,
  value,
  onChange,
  options,
  disabled = false,
  disabledValues = noDisabledValues,
  literalOptions = false,
  editable = false,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: string[][];
  disabled?: boolean;
  disabledValues?: string[];
  literalOptions?: boolean;
  editable?: boolean;
  toggleLabel?: string;
}) {
  const language = useLanguage();
  const translatedLabel = t(label);
  const glassOptions = useMemo(() => {
    const rawItems = options.some(([id]) => id === value)
      ? options
      : [[value, tWithLiterals("{0}（当前配置）", [value])], ...options];
    return rawItems.map(([id, text]) => ({
      value: id,
      label: literalOptions ? text : t(text),
      disabled: disabledValues.includes(id),
    }));
  }, [options, value, disabledValues, literalOptions, language]);

  return (
    <GlassSelect
      label={translatedLabel}
      options={glassOptions}
      value={value}
      onValueChange={(next) => {
        if (next != null && next !== value) onChange(next);
      }}
      search={editable ? t("搜索版本…") : undefined}
      empty={t("没有匹配的版本")}
      disabled={disabled}
      tempo="quick"
      className="nf-glass-select w-full"
    />
  );
}

export function VersionPicker({ label, options, value, disabled, change, unavailable }: {
  label: string; options: string[][]; value: string; disabled: boolean;
  change: (id: string) => void; unavailable?: string;
}) {
  return <Select editable label={label} toggleLabel={t("{0}版本列表", [label])}
    options={options} value={value} disabled={disabled} disabledValues={unavailable ? [unavailable] : []}
    onChange={change}/>;
}
