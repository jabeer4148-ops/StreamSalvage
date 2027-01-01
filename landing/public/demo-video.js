// The demo is a plain link to YouTube with a picture. Pressing it swaps the
// picture for the player, so nothing is loaded from YouTube before that.
document.addEventListener('click', function (event) {
  var link = event.target.closest('a.demo-video');
  if (!link || event.button || event.ctrlKey || event.metaKey || event.shiftKey) return;
  event.preventDefault();

  var player = document.createElement('iframe');
  player.className = 'demo-video';
  player.src = 'https://www.youtube-nocookie.com/embed/' + link.dataset.video + '?autoplay=1&rel=0';
  player.title = 'StreamSalvage demo video';
  player.allow = 'autoplay; encrypted-media; fullscreen; picture-in-picture';
  player.allowFullscreen = true;
  link.replaceWith(player);
  player.focus();
});
