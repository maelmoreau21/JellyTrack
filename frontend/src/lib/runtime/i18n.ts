export type TranslationValue = string | number | boolean | null | TranslationValue[] | { [key: string]: TranslationValue };
export type TranslationDictionary = { [key: string]: TranslationValue };
export interface LocaleState {
  locale: string;
  translations: TranslationDictionary;
  fallbackTranslations: TranslationDictionary;
}
const locales = ['fr', 'en', 'de', 'es', 'it', 'nl', 'pl', 'pt-BR', 'ru', 'zh'];
function resolve(dictionary: TranslationDictionary, path: string): TranslationValue | undefined {
  return path.split('.').reduce<TranslationValue | undefined>((value, key) =>
    value && typeof value === 'object' ? (value as TranslationDictionary)[key] : undefined, dictionary);
}
function fill(text: string, params: Record<string, string | number | boolean>): string {
  for (const [key, replacement] of Object.entries(params)) text = text.replaceAll(`{${key}}`, () => String(replacement));
  return text;
}
export function createI18n(state: LocaleState, renderNavigation: () => unknown, navigate: (path: string, replace: boolean, force: boolean) => unknown) {
  return {
    async init() {
      const fallback = (async () => { try {
        const response = await fetch('/assets/messages/fr.json');
        if (response.ok) state.fallbackTranslations = await response.json();
      } catch { /* Keep the available fallback when the asset cannot be fetched. */ } })();
      if (state.locale === 'fr') {
        await fallback;
        state.translations = state.fallbackTranslations;
        document.documentElement.lang = 'fr';
        localStorage.setItem('jt_locale', 'fr');
      } else await Promise.all([fallback, this.loadLocale(state.locale)]);
      this.applyTranslationsToDOM();
    },
    async loadLocale(locale: string) {
      if (!locales.includes(locale)) locale = 'fr';
      try {
        const response = await fetch(`/assets/messages/${locale}.json`);
        if (response.ok) {
          state.translations = await response.json();
          state.locale = locale;
          document.documentElement.lang = locale;
          localStorage.setItem('jt_locale', locale);
        }
      } catch (error) { console.warn('Failed to load translations for', locale, error); }
    },
    t(path: string, params: Record<string, string | number | boolean> = {}, defaultValue = ''): TranslationValue {
      let value = resolve(state.translations, path);
      if (value === undefined) value = resolve(state.fallbackTranslations, path);
      if (value === undefined) return defaultValue || '';
      return typeof value === 'string' ? fill(value, params) : value;
    },
    /** Text of a counted thing: the value of the key has one entry per plural form of its language. */
    tn(path: string, amount: number | string | null | undefined, params: Record<string, string | number> = {}): string {
      const count = Number(amount) || 0;
      const own = resolve(state.translations, path);
      const value = own ?? resolve(state.fallbackTranslations, path);
      // A text borrowed from French follows the French rules.
      const rules = new Intl.PluralRules(own === undefined ? 'fr' : state.locale);
      const forms = value && typeof value === 'object' ? value as TranslationDictionary : { other: value ?? '' };
      return fill(String(forms[rules.select(count)] ?? forms.other ?? ''), { count: new Intl.NumberFormat(state.locale).format(count), ...params });
    },
    applyTranslationsToDOM() {
      for (const [attribute, target] of [['data-i18n', null], ['data-i18n-placeholder', 'placeholder'], ['data-i18n-aria-label', 'aria-label']] as const) {
        document.querySelectorAll(`[${attribute}]`).forEach((element) => {
          const value = this.t(element.getAttribute(attribute) || '');
          if (typeof value === 'string' && value.trim()) {
            if (target) element.setAttribute(target, value);
            else element.textContent = value;
          }
        });
      }
    },
    async changeLocale(locale: string) {
      await this.loadLocale(locale);
      this.applyTranslationsToDOM();
      renderNavigation();
      navigate(window.location.pathname + window.location.search, true, true);
    }
  };
}
