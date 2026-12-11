# Only the symbolic icons: the theme's own build also wants GTK's icon cache tool.
project('adwaita-icon-theme')
theme = get_option('datadir') / 'icons' / 'Adwaita'
install_data('index.theme', install_dir: theme)
install_subdir('Adwaita/symbolic', install_dir: theme)
