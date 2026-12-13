/* Freestanding string routines required by libfdt. */
#include <string.h>
#include <limits.h>
void *memchr(const void *s,int c,size_t n){
    const unsigned char *p=s;
    while(n--){if(*p==(unsigned char)c)return (void*)p; p++;}
    return NULL;
}
size_t strnlen(const char *s,size_t n){
    size_t i=0; while(i<n && s[i])i++;return i;
}
size_t strlen(const char *s){return strnlen(s,(size_t)-1);}
char *strchr(const char *s,int c){
    do{if(*s==(char)c)return (char*)s;}while(*s++);
    return NULL;
}
char *strrchr(const char *s,int c){
    char *last=NULL;
    do{if(*s==(char)c)last=(char*)s;}while(*s++);
    return last;
}
/* Overlay fixup offsets use decimal digits only. */
unsigned long strtoul(const char *s,char **end,int base){
    unsigned long x=0;
    if(base==10)while(*s>='0' && *s<='9'){
        unsigned int digit=*s++-'0';
        x=x>(ULONG_MAX-digit)/10?ULONG_MAX:x*10+digit;
    }
    if(end)*end=(char*)s;
    return x;
}
