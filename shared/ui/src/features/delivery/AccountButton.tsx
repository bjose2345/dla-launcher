import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, LogIn, LogOut, MonitorX, UserRound } from "lucide-react";
import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";

import { AnchoredPopover } from "../../app/AnchoredPopover";
import { usePresentation } from "../../preferences/PresentationProvider";
import { useDeliverySignIn, useOwnSignInButtonShown } from "./DeliverySignInProvider";
import { SignOutEverywhereDialog } from "./SignOutEverywhereDialog";
import type { DeliveryGateway } from "./types";
import { acceptDeliveryView, DELIVERY_QUERY_KEY, useDelivery } from "./useDelivery";

/**
 * The account in the top bar. Signed out it opens the sign-in window;
 * signed in it shows the account, with a menu that says until when a
 * remembered sign-in lasts, signs out, and signs out of all devices where DLA
 * keeps sign-ins. Nothing where the build cannot reach DLA, and signed out
 * nothing while the page shows its own Sign in.
 */
export function AccountButton({ gateway }: { gateway: DeliveryGateway }) {
  const { locale, t } = usePresentation();
  const queryClient = useQueryClient();
  const view = useDelivery(gateway).data;
  const requestSignIn = useDeliverySignIn();
  const pageSignIn = useOwnSignInButtonShown();
  const [open, setOpen] = useState<"first" | "last" | null>(null);
  const [confirming, setConfirming] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const items = useRef<HTMLDivElement>(null);
  const menuId = useId();
  const account = view?.available ? view.account : null;

  useEffect(() => {
    if (!open) return;
    const list = menuItems(items.current);
    (open === "last" ? list[list.length - 1] : list[0])?.focus();
  }, [open]);
  if (open && !account) setOpen(null);
  if (confirming && !account) setConfirming(false);

  if (!view?.available || (!account && (!requestSignIn || pageSignIn))) return null;

  const close = () => {
    const focusInside = items.current?.contains(document.activeElement) ?? false;
    setOpen(null);
    if (focusInside) button.current?.focus();
  };
  const signOut = () => {
    setOpen(null);
    button.current?.focus();
    void gateway.signOut()
      .then((next) => acceptDeliveryView(queryClient, next))
      .catch(() => queryClient.invalidateQueries({ queryKey: DELIVERY_QUERY_KEY }));
  };
  const everywhere = view.canSignOutEverywhere && gateway.signOutEverywhere ? () => {
    setOpen(null);
    button.current?.focus();
    setConfirming(true);
  } : null;
  const onButtonKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!account || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
    event.preventDefault();
    setOpen(event.key === "ArrowUp" ? "last" : "first");
  };
  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Tab") {
      // The menu sits at the end of the page: Tab goes on from the account
      // button instead, once focus is back there.
      setOpen(null);
      button.current?.focus();
      return;
    }
    const list = menuItems(items.current);
    const at = list.findIndex((item) => item === document.activeElement);
    const next = event.key === "ArrowDown" ? at + 1
      : event.key === "ArrowUp" ? at - 1
        : event.key === "Home" ? 0
          : event.key === "End" ? list.length - 1
            : null;
    if (next === null || list.length === 0) return;
    event.preventDefault();
    list[(next + list.length) % list.length]?.focus();
  };

  const label = account ? t("delivery.signedInAs", { account }) : t("delivery.signIn");
  const until = account && view.signedInUntil ? new Date(view.signedInUntil) : null;
  return (
    <>
      <button
        ref={button}
        className={`app-button app-account-button ${account ? "is-quiet" : "is-primary"}`}
        type="button"
        aria-label={label}
        title={label}
        aria-haspopup={account ? "menu" : undefined}
        aria-expanded={account ? open !== null : undefined}
        aria-controls={account && open ? menuId : undefined}
        onClick={() => {
          if (account) setOpen((current) => (current ? null : "first"));
          else requestSignIn?.();
        }}
        onKeyDown={onButtonKeyDown}
      >
        {account ? <UserRound aria-hidden="true" /> : <LogIn aria-hidden="true" />}
        <span className="app-account-label">{account ?? t("delivery.signIn")}</span>
        {account ? <ChevronDown className="app-account-chevron" aria-hidden="true" /> : null}
      </button>
      {account && open ? (
        <AnchoredPopover
          anchorRef={button}
          id={menuId}
          className="app-action-menu app-account-menu"
          role="menu"
          ariaLabel={label}
          align="end"
          gap={6}
          minimumWidth={220}
          maximumWidth={320}
          onClose={close}
        >
          <div className="app-account-menu-head">
            <UserRound aria-hidden="true" />
            <span>
              <strong title={account}>{account}</strong>
              {until && !Number.isNaN(until.getTime()) ? (
                <small>
                  {t("delivery.signedInUntil", {
                    date: until.toLocaleDateString(locale, { day: "numeric", month: "short" }),
                  })}
                </small>
              ) : null}
            </span>
          </div>
          <div ref={items} className="app-account-menu-items" onKeyDown={onMenuKeyDown}>
            <button type="button" role="menuitem" onClick={signOut}>
              <LogOut aria-hidden="true" />
              {t("delivery.signOut")}
            </button>
            {everywhere ? (
              <button type="button" role="menuitem" onClick={everywhere}>
                <MonitorX aria-hidden="true" />
                {t("delivery.signOutEverywhere")}
              </button>
            ) : null}
          </div>
        </AnchoredPopover>
      ) : null}
      {account && confirming ? (
        <SignOutEverywhereDialog gateway={gateway} onClose={() => setConfirming(false)} />
      ) : null}
    </>
  );
}

function menuItems(container: HTMLElement | null): HTMLElement[] {
  return container ? [...container.querySelectorAll<HTMLElement>('[role="menuitem"]')] : [];
}
