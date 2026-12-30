/* Playwright check for one fixture set. CI runs a11y-walkthrough.cjs for
 * default, community and process-evidence. Keep this out of the live shell. */
module.exports = async function mobileLayouts(browser, url, fontSize = 16) {
  const context = await browser.newContext({
    viewport: { width: 320, height: 740 }, isMobile: true, hasTouch: true, reducedMotion: 'reduce'
  });
  const rows = [];
  try {
    const page = await context.newPage();
    const set = new URL(url).searchParams.get('set');
    for (const lang of ['en', 'ar', 'qps-ploc']) {
      await page.goto(url + '&lang=' + lang);
      // An empty page or the wrong fixture could fit at any width.
      for (const selector of ['#domains-list > li', '#cards-list > li', '#receipts-list > li',
        'details > summary', set === 'process-evidence' ? '#evidence-export-body li' :
          set === 'community' ? '#domains-list h3:has-text("Maple Street")' : '#pending-publish-list > li']) {
        await page.locator(selector).first().waitFor({ state: 'visible', timeout: 8000 });
      }
      await page.locator('#language-select').focus();
      for (const expanded of [false, true]) {
        await page.locator('details').evaluateAll((nodes, open) => {
          for (const node of nodes) node.open = open;
        }, expanded);
        for (const width of [320, 360, 375, 412]) {
          await page.setViewportSize({ width, height: 740 });
          const result = await page.evaluate(({ lang, width, fontSize }) => {
            // On mobile, innerWidth can grow to match overflowing content.
            const root = document.documentElement;
            const select = document.querySelector('#language-select');
            const style = getComputedStyle(select);
            // A silently ignored browser flag or a fixed-size override must fail.
            const rootSize = parseFloat(getComputedStyle(root).fontSize);
            const selectSize = parseFloat(style.fontSize);
            if (rootSize !== fontSize || selectSize < fontSize) {
              throw new Error(`Expected ${fontSize}px text, got root ${rootSize}px and select ${selectSize}px`);
            }
            const ring = parseFloat(style.outlineOffset) + parseFloat(style.outlineWidth);
            const box = select.getBoundingClientRect();
            // Measure this option with the browser's own arrow, font and padding.
            const option = select.selectedOptions[0];
            if (!option?.label.trim()) throw new Error(`Missing language label for ${lang}`);
            const probe = select.cloneNode(false);
            probe.removeAttribute('id');
            probe.append(option.cloneNode(true));
            probe.style.cssText = 'position:fixed;visibility:hidden;inline-size:max-content;max-inline-size:none';
            // Preserve text metrics and insets even when styled by the original ID.
            for (const key of ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontStretch',
              'letterSpacing', 'wordSpacing', 'textTransform', 'textIndent', 'paddingInlineStart',
              'paddingInlineEnd', 'borderInlineStartWidth', 'borderInlineEndWidth', 'appearance']) {
              probe.style[key] = style[key];
            }
            select.after(probe);
            const requiredWidth = probe.getBoundingClientRect().width;
            probe.remove();
            const labelFits = requiredWidth <= box.width + 0.5;
            const notice = document.getElementById('language-notice');
            const rtl = lang === 'ar';
            const languageOK = labelFits && select.value === lang && root.dir === (rtl ? 'rtl' : 'ltr') &&
              root.lang === (lang === 'qps-ploc' ? 'en-x-ploc' : 'en') &&
              (!rtl || (select.getAttribute('aria-describedby') === notice?.id &&
                notice?.getClientRects().length > 0 && notice.innerText.includes('remains in English') &&
                notice.scrollWidth <= notice.clientWidth && notice.scrollHeight <= notice.clientHeight));
            const focusOK = select.matches(':focus-visible') && style.outlineStyle !== 'none' &&
              ring > 0 && box.left >= ring && box.right + ring <= width && box.height >= 44;
            const summaries = Array.from(document.querySelectorAll('main summary'))
              .filter(control => control.getClientRects().length);
            const names = summaries.map(control => control.getAttribute('aria-label') || control.innerText);
            const summariesOK = summaries.length > 0 && new Set(names).size === names.length &&
              summaries.every((control, i) => {
                const rect = control.getBoundingClientRect();
                return rect.height >= 44 && rect.width >= 44 &&
                  names[i].trim().startsWith(control.innerText.trim());
              });
            const fits = root.clientWidth === width && root.scrollWidth <= root.clientWidth;
            return { summariesOK, client: root.clientWidth, scroll: root.scrollWidth, fits, languageOK, focusOK, labelFits, requiredWidth, availableWidth: box.width };
          }, { lang, width, fontSize });
          rows.push({ fontSize, lang, expanded, width, ...result });
        }
      }
    }
    return rows;
  } finally {
    await context.close();
  }
};
