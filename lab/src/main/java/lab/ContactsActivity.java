package org.telegram.ui;
public class ContactsActivity { public interface ContactsActivityDelegate { void didSelectContact(Object user,String param,ContactsActivity activity); } }
