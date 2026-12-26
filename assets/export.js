// Theme picker and keys for an exported session. The theme chosen at export
// time is the one written on <html>; nothing is restored from storage.
(function () {
  'use strict'
  var root = document.documentElement
  var menu = document.getElementById('theme-menu')
  var toggle = document.getElementById('theme-toggle')
  var help = document.getElementById('help-overlay')
  var options = Array.prototype.slice.call(document.querySelectorAll('.theme-option'))
  var keys = options.map(function (o) { return o.dataset.theme })

  function setTheme(key) {
    root.dataset.theme = key
    options.forEach(function (o) {
      var active = o.dataset.theme === key
      o.classList.toggle('active', active)
      if (active) {
        toggle.querySelector('.btn-label').textContent = o.textContent
        o.scrollIntoView({ block: 'nearest' })
      }
    })
  }
  function step(delta) {
    setTheme(keys[(keys.indexOf(root.dataset.theme) + delta + keys.length) % keys.length])
  }
  function menuOpen() { return menu.classList.contains('open') }

  function flip(button, cls) {
    var off = document.body.classList.toggle(cls)
    button.setAttribute('aria-pressed', String(!off))
  }
  var thinking = document.getElementById('toggle-thinking')
  var tools = document.getElementById('toggle-tools')
  var folds = document.getElementById('toggle-folds')

  function toggleFolds() {
    var all = document.querySelectorAll('.session details')
    var open = Array.prototype.some.call(all, function (d) { return !d.open })
    all.forEach(function (d) { d.open = open })
    folds.textContent = open ? 'collapse' : 'expand'
  }
  function jump(delta) {
    var prompts = Array.prototype.slice.call(document.querySelectorAll('.session > .turn-user'))
    var top = 60
    var next = delta > 0
      ? prompts.find(function (p) { return p.getBoundingClientRect().top > top + 4 })
      : prompts.reverse().find(function (p) { return p.getBoundingClientRect().top < top - 4 })
    if (next) window.scrollBy(0, next.getBoundingClientRect().top - top)
  }

  toggle.addEventListener('click', function (e) {
    menu.classList.toggle('open')
    e.stopPropagation()
  })
  options.forEach(function (o) {
    o.addEventListener('click', function () { setTheme(o.dataset.theme) })
  })
  document.addEventListener('click', function () { menu.classList.remove('open') })
  if (thinking) thinking.addEventListener('click', function () { flip(thinking, 'hide-thinking') })
  if (tools) tools.addEventListener('click', function () { flip(tools, 'hide-tools') })
  folds.addEventListener('click', toggleFolds)
  document.getElementById('help-btn').addEventListener('click', function () { help.hidden = false })
  help.addEventListener('click', function (e) {
    if (e.target === help || e.target.classList.contains('kbd-close')) help.hidden = true
  })

  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return
    var handled = true
    switch (e.key) {
      case '?': help.hidden = !help.hidden; break
      case 'Escape': help.hidden = true; menu.classList.remove('open'); break
      case 't': menu.classList.toggle('open'); break
      case '[': step(-1); break
      case ']': step(1); break
      case 'ArrowUp': if (menuOpen()) step(-1); else handled = false; break
      case 'ArrowDown': if (menuOpen()) step(1); else handled = false; break
      case 'Enter': if (menuOpen()) menu.classList.remove('open'); else handled = false; break
      case 'j': jump(1); break
      case 'k': jump(-1); break
      case 'e': toggleFolds(); break
      case 'i': if (thinking) flip(thinking, 'hide-thinking'); break
      case 'o': if (tools) flip(tools, 'hide-tools'); break
      case 'g': window.scrollTo(0, 0); break
      case 'G': window.scrollTo(0, document.body.scrollHeight); break
      default: handled = false
    }
    if (handled) e.preventDefault()
  })

  setTheme(root.dataset.theme)
}())
