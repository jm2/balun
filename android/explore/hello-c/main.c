/* The smallest GTK application: one window with a label and a button. */
#include <gtk/gtk.h>

static void
on_clicked (GtkButton *button, gpointer label)
{
  static int clicks = 0;
  g_autofree char *text = g_strdup_printf ("Clicked %d times", ++clicks);
  gtk_label_set_text (GTK_LABEL (label), text);
}

static void
activate (GtkApplication *app, gpointer user_data)
{
  GtkWidget *window = gtk_application_window_new (app);
  GtkWidget *box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 12);
  GtkWidget *label = gtk_label_new ("Hello from GTK on Android");
  GtkWidget *button = gtk_button_new_with_label ("Click");

  gtk_window_set_title (GTK_WINDOW (window), "Hello C");
  gtk_window_set_default_size (GTK_WINDOW (window), 480, 320);
  gtk_widget_set_valign (box, GTK_ALIGN_CENTER);
  g_signal_connect (button, "clicked", G_CALLBACK (on_clicked), label);
  gtk_box_append (GTK_BOX (box), label);
  gtk_box_append (GTK_BOX (box), button);
  gtk_window_set_child (GTK_WINDOW (window), box);
  gtk_window_present (GTK_WINDOW (window));
}

int
main (int argc, char **argv)
{
  GtkApplication *app = gtk_application_new ("io.github.jm2.balun.HelloC",
                                             G_APPLICATION_DEFAULT_FLAGS);
  g_signal_connect (app, "activate", G_CALLBACK (activate), NULL);
  int status = g_application_run (G_APPLICATION (app), argc, argv);
  g_object_unref (app);
  return status;
}
