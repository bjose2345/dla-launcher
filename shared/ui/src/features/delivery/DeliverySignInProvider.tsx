import { useQueryClient } from "@tanstack/react-query";
import { createContext, useCallback, useContext, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { DeliverySignIn } from "./DeliverySignIn";
import type { DeliveryGateway, DeliveryView } from "./types";
import { acceptDeliveryView } from "./useDelivery";

/** Opens the sign-in window; `then` runs once the member is signed in. */
export type RequestSignIn = (then?: (view: DeliveryView) => void) => void;

const SignInContext = createContext<RequestSignIn | null>(null);

interface SignPlaces {
  shown: boolean;
  place(): () => void;
}

const SignPlacesContext = createContext<SignPlaces | null>(null);

/**
 * The launcher's one sign-in window. Every place that needs a sign-in asks
 * for this one, so two never open at once; a place that asks while it is
 * open gets the same window.
 */
export function DeliverySignInProvider({
  gateway,
  onOpenExternal,
  children,
}: {
  gateway?: DeliveryGateway;
  onOpenExternal?: (url: string) => Promise<void>;
  children: ReactNode;
}) {
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const then = useRef<((view: DeliveryView) => void) | null>(null);
  const request = useCallback<RequestSignIn>((next) => {
    if (next) then.current = next;
    setOpen(true);
  }, []);
  const close = () => {
    then.current = null;
    setOpen(false);
  };
  const [signs, setSigns] = useState(0);
  const place = useCallback(() => {
    setSigns((count) => count + 1);
    return () => setSigns((count) => count - 1);
  }, []);
  const places = useMemo<SignPlaces>(() => ({ shown: signs > 0, place }), [signs, place]);

  return (
    <SignInContext.Provider value={gateway ? request : null}>
      <SignPlacesContext.Provider value={places}>
        {children}
      </SignPlacesContext.Provider>
      {open && gateway ? (
        <DeliverySignIn
          gateway={gateway}
          onSignedIn={(view) => {
            acceptDeliveryView(queryClient, view);
            const after = then.current;
            close();
            after?.(view);
          }}
          onClose={close}
          onOpenExternal={onOpenExternal}
        />
      ) : null}
    </SignInContext.Provider>
  );
}

/** Asks for the sign-in window; null where the launcher cannot sign in. */
export function useDeliverySignIn(): RequestSignIn | null {
  return useContext(SignInContext);
}

/**
 * Keeps the top bar's Sign in away while `shown`: the page shows its own,
 * and one is enough.
 */
export function useOwnSignInButton(shown: boolean): void {
  const places = useContext(SignPlacesContext);
  const place = places?.place;
  useLayoutEffect(() => (shown && place ? place() : undefined), [shown, place]);
}

/** Whether a page shows its own Sign in now. */
export function useOwnSignInButtonShown(): boolean {
  return useContext(SignPlacesContext)?.shown ?? false;
}
