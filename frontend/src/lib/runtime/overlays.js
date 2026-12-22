// Toast messages and the action dialog.
export const Toast = {
  show(message, type = 'info', duration = 3500) {
    const container = document.getElementById('toast-container');
    if (!container) return;
    const el = document.createElement('div');
    el.className = `toast toast-${type}`;
    el.textContent = message;
    container.appendChild(el);

    setTimeout(() => {
      el.style.opacity = '0';
      el.style.transform = 'translateY(10px)';
      setTimeout(() => el.remove(), 250);
    }, duration);
  },
  success(msg) { this.show(msg, 'success'); },
  error(msg) { this.show(msg, 'error', 4500); },
  info(msg) { this.show(msg, 'info'); },
};

export function createModal(I18n) {
  const Modal = {
    activeCleanup: null,
    showAction({ title, bodyHtml, confirmText = I18n.t('ui.confirm'), cancelText = I18n.t('ui.cancel'), onConfirm }) {
      this.closeAction();
      const previousFocus = document.activeElement;
      const modal = document.getElementById('action-modal');
      const titleEl = document.getElementById('action-modal-title');
      const bodyEl = document.getElementById('action-modal-body');
      const confirmBtn = document.getElementById('action-modal-confirm');
      const cancelBtn = document.getElementById('action-modal-cancel');
      const closeBtn = document.getElementById('action-modal-close');

      titleEl.textContent = title;
      bodyEl.innerHTML = bodyHtml;
      confirmBtn.textContent = confirmText;
      cancelBtn.textContent = cancelText;

      const cleanup = () => {
        modal.classList.remove('open');
        modal.removeEventListener('click', backdrop);
        document.removeEventListener('keydown', keyboard);
        this.activeCleanup = null;
        confirmBtn.disabled = false;
        confirmBtn.replaceWith(confirmBtn.cloneNode(true));
        cancelBtn.replaceWith(cancelBtn.cloneNode(true));
        closeBtn.replaceWith(closeBtn.cloneNode(true));
        if (previousFocus?.isConnected) previousFocus.focus();
      };

      const backdrop = event => { if (event.target === modal) cleanup(); };
      const keyboard = event => {
        if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); cleanup(); }
        if (event.key !== 'Tab') return;
        const targets = [...modal.querySelectorAll('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex="0"]')].filter(element => element.getClientRects().length);
        const first = targets[0], last = targets.at(-1);
        if (!first) return;
        if (event.shiftKey && (document.activeElement === first || !modal.contains(document.activeElement))) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && (document.activeElement === last || !modal.contains(document.activeElement))) { event.preventDefault(); first.focus(); }
      };
      this.activeCleanup = cleanup;

      document.getElementById('action-modal-cancel').onclick = cleanup;
      document.getElementById('action-modal-close').onclick = cleanup;
      document.getElementById('action-modal-confirm').onclick = async () => {
        if (confirmBtn.disabled) return;
        confirmBtn.disabled = true;
        try {
          if (onConfirm && await onConfirm() === false) return;
          if (this.activeCleanup === cleanup) cleanup();
        } catch (error) { Toast.error(error.message); }
        finally { if (confirmBtn.isConnected) confirmBtn.disabled = false; }
      };

      modal.classList.add('open');
      modal.addEventListener('click', backdrop);
      document.addEventListener('keydown', keyboard);
      (bodyEl.querySelector('input, textarea, select') || cancelBtn).focus();
    },

    closeAction() {
      if (this.activeCleanup) { this.activeCleanup(); return; }
      const modal = document.getElementById('action-modal');
      if (modal) modal.classList.remove('open');
    },
  };
  return Modal;
}
