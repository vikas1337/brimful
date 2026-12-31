// Each clip plays once whenever it comes into view, and rests on its last picture.
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
if (calm) document.querySelector('.pour').poster = 'pour-end.jpg';
else {
  const watch = new IntersectionObserver(seen => {
    for (const { target: v, isIntersecting: here } of seen) here ? v.play().catch(() => {}) : v.pause();
  }, { threshold: .35 });
  document.querySelectorAll('video:not([controls])').forEach(v => watch.observe(v));
}

// The program runs on Windows and Macs. On a phone, the useful thing is getting this page over to the computer.
if (/Android|iPhone|iPad/.test(navigator.userAgent) || navigator.maxTouchPoints > 1 && /Mac/.test(navigator.platform)) {
  const said = document.querySelector('#said');
  document.querySelectorAll('.download').forEach(a => { a.hidden = true; });
  document.querySelectorAll('.share').forEach(b => {
    b.hidden = false;
    b.onclick = async () => {
      const url = 'https://brimful.vikashegde.xyz/';
      if (navigator.share) return navigator.share({ title: 'Brimful', url }).catch(() => {});
      said.textContent = await navigator.clipboard.writeText(url).then(() => 'Link copied', () => 'Open brimful.vikashegde.xyz on your computer');
      setTimeout(() => { said.textContent = ''; }, 4000);
    };
  });
} else if (/Mac/.test(navigator.platform)) document.body.classList.add('on-mac');
