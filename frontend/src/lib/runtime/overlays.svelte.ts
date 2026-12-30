// Toast messages and the action dialog: state and services. Toasts.svelte and ActionDialog.svelte display them.
import { flushSync, type Snippet } from 'svelte';
import type { createI18n } from './i18n';

type ToastType = 'info' | 'success' | 'error';
interface ToastMessage { id: number; message: string; type: ToastType; leaving: boolean }

export interface DialogOptions {
  title: string;
  /** Stays mounted, hidden, until the next dialog opens. */
  body?: Snippet;
  confirmText?: string;
  cancelText?: string;
  /** Returning `false` keeps the dialog open. */
  onConfirm?: () => unknown;
}
interface Dialog extends DialogOptions { confirmText: string; cancelText: string; busy: boolean }

export const overlays = $state({
  toasts: [] as ToastMessage[],
  dialog: null as Dialog | null,
  open: false,
});

let lastToast = 0;

export const Toast = {
  show(message: string, type: ToastType = 'info', duration = 3500) {
    const id = ++lastToast;
    overlays.toasts.push({ id, message, type, leaving: false });
    setTimeout(() => {
      const toast = overlays.toasts.find(item => item.id === id);
      if (toast) toast.leaving = true;
      setTimeout(() => { overlays.toasts = overlays.toasts.filter(item => item.id !== id); }, 250);
    }, duration);
  },
  success(message: string) { this.show(message, 'success'); },
  error(message: string) { this.show(message, 'error', 4500); },
  info(message: string) { this.show(message, 'info'); },
};

export function createModal(I18n: ReturnType<typeof createI18n>) {
  return {
    get isOpen() { return overlays.open; },

    showAction(options: DialogOptions) {
      this.closeAction();
      // Synchronous, so that the caller finds the dialog open and focused.
      flushSync(() => {
        overlays.dialog = {
          ...options,
          confirmText: options.confirmText ?? String(I18n.t('ui.confirm')),
          cancelText: options.cancelText ?? String(I18n.t('ui.cancel')),
          busy: false,
        };
        overlays.open = true;
      });
    },

    closeAction() {
      if (overlays.open) flushSync(() => { overlays.open = false; });
    },
  };
}
