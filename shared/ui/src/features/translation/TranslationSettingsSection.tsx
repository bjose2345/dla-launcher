import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Check, CheckCircle2, Languages, LoaderCircle } from "lucide-react";
import { useEffect, useId, useState, type ReactNode } from "react";

import { Switch } from "../../app/Switch";
import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { SettingsSection } from "../../preferences/SettingsSection";
import { translationSettingsKey } from "./GameTranslationTab";
import { TranslatorHelpDialog } from "./TranslatorHelpDialog";
import {
  localModelDefaults,
  type SpeechServerAnswer,
  type TranslationGateway,
  type TranslationSettings,
  type TranslatorSettings,
} from "./types";

type Kind = TranslatorSettings["kind"];

/**
 * Settings › Translation: the player's own translator. Each change saves as
 * it is made; Test translator tries what the fields hold.
 */
export function TranslationSettingsSection({ gateway }: { gateway: TranslationGateway }) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const settings = useQuery({ queryKey: translationSettingsKey, queryFn: () => gateway.readSettings() });
  const [kind, setKind] = useState<Kind>("localModel");
  const [address, setAddress] = useState<string>(localModelDefaults.address);
  const [model, setModel] = useState<string>(localModelDefaults.model);
  const [freePlan, setFreePlan] = useState(true);
  const [deeplKey, setDeeplKey] = useState("");
  const [modelKey, setModelKey] = useState("");
  const [help, setHelp] = useState(false);

  // The saved settings fill the fields once they arrive.
  useEffect(() => {
    const translator = settings.data?.translator;
    if (!translator) return;
    setKind(translator.kind);
    if (translator.kind === "localModel") {
      setAddress(translator.address);
      setModel(translator.model);
    } else {
      setFreePlan(translator.freePlan);
    }
  }, [settings.data]);

  const translator = (next: Partial<{ kind: Kind; address: string; model: string; freePlan: boolean }> = {}) => {
    const value = { kind, address, model, freePlan, ...next };
    return value.kind === "localModel"
      ? { kind: "localModel" as const, address: value.address.trim(), model: value.model.trim() }
      : { kind: "deepl" as const, freePlan: value.freePlan };
  };
  const save = useMutation({
    mutationFn: ({ next, key }: { next: TranslatorSettings; key?: string }) =>
      gateway.saveSettings({ translator: next, key }),
    onSuccess: (saved: TranslationSettings) => {
      queryClient.setQueryData(translationSettingsKey, saved);
      void queryClient.invalidateQueries({ queryKey: ["translation", "game"] });
      void queryClient.invalidateQueries({ queryKey: ["library", "made-subtitles"] });
    },
  });
  // A translator that works is the one the player wants: it is kept.
  const typedKey = () => (kind === "deepl" ? deeplKey : modelKey).trim() || undefined;
  const test = useMutation({
    mutationFn: () => gateway.testTranslator(translator(), typedKey()),
    onSuccess: () => save.mutate({ next: translator(), key: typedKey() }),
  });
  const keySaved = settings.data?.translator?.kind === kind && settings.data.keySaved;
  const saveChange = (next: Partial<{ kind: Kind; address: string; model: string; freePlan: boolean }>) => {
    test.reset();
    save.mutate({ next: translator(next) });
  };

  return (
    <SettingsSection
      icon={<Languages aria-hidden="true" />}
      title={t("settings.translation")}
      description={t("settings.translationDescription")}
    >
      <fieldset className="translation-settings-choice">
        <legend>{t("settings.translator")}</legend>
        <div className="settings-options">
          {(["localModel", "deepl"] as const).map((value) => (
            <button
              className={`settings-option${kind === value ? " selected" : ""}`}
              type="button"
              aria-pressed={kind === value}
              disabled={settings.isPending}
              key={value}
              onClick={() => {
                setKind(value);
                saveChange({ kind: value });
              }}
            >
              <span>
                <strong>{t(value === "localModel" ? "settings.translatorLocal" : "settings.translatorDeepl")}</strong>
                <small className="translation-settings-option-help">
                  {t(value === "localModel" ? "settings.translatorLocalHelp" : "settings.translatorDeeplHelp")}
                </small>
              </span>
              <Check className="settings-option-check" aria-hidden="true" />
            </button>
          ))}
        </div>
      </fieldset>

      {kind === "localModel" ? (
        <div className="translation-settings-fields">
          <Field label={t("settings.translatorAddress")} help={t("settings.translatorAddressHelp")}>
            {(props) => (
              <input
                {...props}
                className="library-manage-input"
                type="url"
                value={address}
                spellCheck={false}
                onChange={(event) => setAddress(event.target.value)}
                onBlur={() => saveChange({})}
              />
            )}
          </Field>
          <Field label={t("settings.translatorModel")} help={t("settings.translatorModelHelp")}>
            {(props) => (
              <input
                {...props}
                className="library-manage-input"
                type="text"
                value={model}
                spellCheck={false}
                onChange={(event) => setModel(event.target.value)}
                onBlur={() => saveChange({})}
              />
            )}
          </Field>
          <Field label={t("settings.modelKey")} help={t(keySaved ? "settings.modelKeySaved" : "settings.modelKeyHelp")}>
            {(props) => (
              <input
                {...props}
                className="library-manage-input"
                type="password"
                value={modelKey}
                autoComplete="off"
                placeholder={keySaved ? "••••••••" : undefined}
                onChange={(event) => setModelKey(event.target.value)}
                onBlur={() => {
                  if (modelKey.trim()) {
                    test.reset();
                    save.mutate({ next: translator(), key: modelKey.trim() });
                  }
                }}
              />
            )}
          </Field>
          {keySaved ? (
            <button
              className="library-manage-link"
              type="button"
              onClick={() => {
                setModelKey("");
                test.reset();
                save.mutate({ next: translator(), key: "" });
              }}
            >
              {t("settings.modelKeyRemove")}
            </button>
          ) : null}
        </div>
      ) : (
        <div className="translation-settings-fields">
          <Field
            label={t("settings.deeplKey")}
            help={t(keySaved ? "settings.deeplKeySaved" : "settings.deeplKeyHelp")}
          >
            {(props) => (
              <input
                {...props}
                className="library-manage-input"
                type="password"
                value={deeplKey}
                autoComplete="off"
                placeholder={keySaved ? "••••••••" : undefined}
                onChange={(event) => setDeeplKey(event.target.value)}
                onBlur={() => {
                  if (deeplKey.trim()) {
                    test.reset();
                    save.mutate({ next: translator(), key: deeplKey.trim() });
                  }
                }}
              />
            )}
          </Field>
          <Switch
            checked={freePlan}
            label={t("settings.deeplFreePlan")}
            help={t("settings.deeplFreePlanHelp")}
            onChange={(next) => {
              setFreePlan(next);
              saveChange({ freePlan: next });
            }}
          />
        </div>
      )}

      <div className="translation-settings-test">
        <button className="app-button is-quiet" type="button" disabled={test.isPending} onClick={() => test.mutate()}>
          {test.isPending ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
          {t(test.isPending ? "settings.translatorTesting" : "settings.translatorTest")}
        </button>
        {test.data ? (
          <p className="translation-settings-result is-ok" role="status">
            <CheckCircle2 aria-hidden="true" />
            <span>
              {t("settings.translatorWorks", {
                source: test.data.source,
                english: test.data.english,
                seconds: test.data.seconds.toFixed(1),
              })}
            </span>
          </p>
        ) : null}
        {test.error ? (
          <p className="translation-settings-result is-problem" role="alert">
            <AlertTriangle aria-hidden="true" />
            <span>{t("settings.translatorFailed", { error: String(test.error) })}</span>
          </p>
        ) : null}
      </div>

      <p className="settings-note translation-settings-foot">
        <button className="translation-help-link" type="button" onClick={() => setHelp(true)}>
          {t("translation.howToSetUp")}
        </button>
        <span>{t("settings.translationEngines")}</span>
      </p>

      {gateway.saveSpeechServer && gateway.testSpeechServer ? (
        <SpeechServerFields gateway={gateway} settings={settings.data} />
      ) : null}
      {settings.error ?? save.error ? (
        <p className="app-callout" role="alert">
          {t("common.requestFailed", { error: String(settings.error ?? save.error) })}
        </p>
      ) : null}
      {help ? <TranslatorHelpDialog gateway={gateway} onClose={() => setHelp(false)} /> : null}
    </SettingsSection>
  );
}

const SPEECH_ANSWERS: Record<SpeechServerAnswer, MessageKey> = {
  works: "settings.speechWorks",
  busy: "settings.speechBusy",
  unreachable: "settings.speechUnreachable",
  refused: "settings.speechRefused",
  unusable: "settings.speechUnusable",
};

/**
 * The speech server that hears voice works to make their subtitles
 * (ADR 0112). Saved as it is left; a test that works keeps it.
 */
function SpeechServerFields({
  gateway,
  settings,
}: {
  gateway: TranslationGateway;
  settings: TranslationSettings | undefined;
}) {
  const { t } = usePresentation();
  const queryClient = useQueryClient();
  const [address, setAddress] = useState("");
  const [model, setModel] = useState("");

  useEffect(() => {
    const speech = settings?.speech;
    setAddress(speech?.address ?? "");
    setModel(speech?.model ?? "");
  }, [settings?.speech]);

  const save = useMutation({
    mutationFn: () => gateway.saveSpeechServer?.(address.trim(), model.trim()) ?? Promise.reject(new Error("unavailable")),
    onSuccess: (saved: TranslationSettings) => {
      queryClient.setQueryData(translationSettingsKey, saved);
      void queryClient.invalidateQueries({ queryKey: ["library", "made-subtitles"] });
    },
  });
  const test = useMutation({
    mutationFn: () => gateway.testSpeechServer?.(address.trim(), model.trim()) ?? Promise.reject(new Error("unavailable")),
    onSuccess: (result) => {
      if (result.answer === "works") save.mutate();
    },
  });
  const saved = settings?.speech;
  const leave = () => {
    if (address.trim() === (saved?.address ?? "") && model.trim() === (saved?.model ?? "")) return;
    test.reset();
    save.mutate();
  };
  const answer = test.data?.answer;

  return (
    <fieldset className="translation-settings-speech">
      <legend>{t("settings.speechServer")}</legend>
      <p className="settings-note">{t("settings.speechServerHelp")}</p>
      <div className="translation-settings-fields">
        <Field label={t("settings.speechAddress")} help={t("settings.speechAddressHelp")}>
          {(props) => (
            <input
              {...props}
              className="library-manage-input"
              type="url"
              value={address}
              spellCheck={false}
              placeholder="http://127.0.0.1:8000"
              onChange={(event) => setAddress(event.target.value)}
              onBlur={leave}
            />
          )}
        </Field>
        <Field label={t("settings.speechModel")} help={t("settings.speechModelHelp")}>
          {(props) => (
            <input
              {...props}
              className="library-manage-input"
              type="text"
              value={model}
              spellCheck={false}
              onChange={(event) => setModel(event.target.value)}
              onBlur={leave}
            />
          )}
        </Field>
      </div>
      <div className="translation-settings-test">
        <button
          className="app-button is-quiet"
          type="button"
          disabled={test.isPending || !address.trim()}
          onClick={() => test.mutate()}
        >
          {test.isPending ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
          {t(test.isPending ? "settings.speechTesting" : "settings.speechTest")}
        </button>
        {answer ? (
          <p
            className={`translation-settings-result ${answer === "works" ? "is-ok" : "is-problem"}`}
            role={answer === "works" ? "status" : "alert"}
          >
            {answer === "works" ? <CheckCircle2 aria-hidden="true" /> : <AlertTriangle aria-hidden="true" />}
            <span>{t(SPEECH_ANSWERS[answer], { seconds: (test.data?.seconds ?? 0).toFixed(1) })}</span>
          </p>
        ) : null}
        {test.error ?? save.error ? (
          <p className="translation-settings-result is-problem" role="alert">
            <AlertTriangle aria-hidden="true" />
            <span>{t("common.requestFailed", { error: String(test.error ?? save.error) })}</span>
          </p>
        ) : null}
      </div>
    </fieldset>
  );
}

/** A labelled text field with its help line, named by the label alone. */
function Field({
  label,
  help,
  children,
}: {
  label: string;
  help: string;
  children: (props: { id: string; "aria-describedby": string }) => ReactNode;
}) {
  const id = useId();
  const helpId = useId();
  return (
    <div className="translation-settings-field">
      <label htmlFor={id}>{label}</label>
      {children({ id, "aria-describedby": helpId })}
      <small id={helpId}>{help}</small>
    </div>
  );
}
