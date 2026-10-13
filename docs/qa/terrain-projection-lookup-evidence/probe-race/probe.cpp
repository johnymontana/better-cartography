#include <ogr_srs_api.h>
#include <cpl_string.h>
#include <proj.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <thread>
#include <vector>
using Clock = std::chrono::steady_clock;
static std::string hex(const std::string& s) {
  std::ostringstream o;
  for (unsigned char c:s) o << std::hex << std::setfill('0') << std::setw(2) << unsigned(c);
  return o.str();
}
static std::vector<std::string> paths() {
  char** p=OSRGetPROJSearchPaths();
  std::vector<std::string> out;
  if(!p) { out.emplace_back("<NULL list>"); return out; }
  for(size_t i=0;i<128 && p[i];++i) {
    size_t n=strnlen(p[i],4096);
    out.emplace_back(p[i],n);
    if(n==4096) out.emplace_back("<path at diagnostic limit>");
  }
  CSLDestroy(p);
  return out;
}
static void emit_paths(const std::vector<std::string>& p) {
  std::cout << '[';
  for(size_t i=0;i<p.size();++i) { if(i)std::cout<<','; std::cout << '"' << hex(p[i]) << '"'; }
  std::cout << ']';
}
static void logger(void*,int level,const char* message) {
  std::fprintf(stderr,"PROJ_DIAGNOSTIC level=%d message=%s\n",level,message?message:"<NULL>");
}
int main() {
  const auto baseline=paths();
  std::atomic<bool> start{false},stop{false};
  std::atomic<unsigned long long> versions{0};
  const auto begin=Clock::now();
  std::thread other([&] {
    while(!start.load(std::memory_order_acquire)) std::this_thread::yield();
    while(!stop.load(std::memory_order_relaxed)) {
      int a=0,b=0,c=0; OSRGetPROJVersion(&a,&b,&c);
      versions.fetch_add(1,std::memory_order_relaxed);
    }
  });
  std::vector<std::string> bad;
  bool mismatch=false;
  unsigned long long gets=0;
  start.store(true,std::memory_order_release);
  while(gets<1000000 && Clock::now()-begin<std::chrono::seconds(10)) {
    auto current=paths(); ++gets;
    if(current!=baseline) { mismatch=true; bad=std::move(current); break; }
  }
  stop.store(true,std::memory_order_relaxed); other.join();
  std::cout << "{\"mismatch\":" << (mismatch?"true":"false") << ",\"getter_calls\":"<<gets
    <<",\"version_calls\":"<<versions.load()<<",\"elapsed_seconds\":"<<std::chrono::duration<double>(Clock::now()-begin).count()
    <<",\"baseline_paths_hex\":"; emit_paths(baseline);
  std::cout<<",\"observed_paths_hex\":";emit_paths(bad);
  if(mismatch) {
    PJ_CONTEXT* ctx=proj_context_create();
    proj_context_set_enable_network(ctx,0);
    proj_log_func(ctx,nullptr,logger);
    std::vector<const char*> raw; for(const auto& s:bad)raw.push_back(s.c_str());
    proj_context_set_search_paths(ctx,int(raw.size()),raw.data());
    const char* db=proj_context_get_database_path(ctx);
    std::cout<<",\"copied_bad_paths_database_is_null\":"<<(db?"false":"true")
      <<",\"context_errno\":"<<proj_context_errno(ctx)<<",\"database_path_hex\":\""<<hex(db?std::string(db):std::string())<<'"';
    proj_context_destroy(ctx);
  }
  std::cout << "}\n";
  return mismatch?2:0;
}
