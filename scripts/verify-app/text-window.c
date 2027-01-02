// Shows the text in the first argument with all of it selected, so Parrot can
// copy it. Prints "ready" once the window is up. The Linux version of
// text-window.swift, without the clipboard, which only the virtual screen has.
#include <gtk/gtk.h>

static gboolean on_map(GtkWidget *window, GdkEvent *event, gpointer data) {
  (void)window, (void)event, (void)data;
  puts("ready");
  fflush(stdout);
  return FALSE;
}

int main(int argc, char **argv) {
  // Without the arguments, because GTK would remove a text such as "--name=x".
  gtk_init(NULL, NULL);
  GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  gtk_window_set_title(GTK_WINDOW(window), "Text for Parrot to read");
  gtk_window_set_default_size(GTK_WINDOW(window), 560, 200);

  GtkWidget *view = gtk_text_view_new();
  gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(view), GTK_WRAP_WORD);
  GtkTextBuffer *buffer = gtk_text_view_get_buffer(GTK_TEXT_VIEW(view));
  gtk_text_buffer_set_text(buffer, argc > 1 ? argv[1] : "", -1);
  GtkTextIter start, end;
  gtk_text_buffer_get_bounds(buffer, &start, &end);
  gtk_text_buffer_select_range(buffer, &start, &end);

  gtk_container_add(GTK_CONTAINER(window), view);
  g_signal_connect(window, "map-event", G_CALLBACK(on_map), NULL);
  gtk_widget_show_all(window);
  gtk_widget_grab_focus(view);
  gtk_main();
  return 0;
}
