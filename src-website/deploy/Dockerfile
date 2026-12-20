# Slim static container for branchlab.dev. Build context is the src-website
# directory (dist/ must exist — run `npm run build` first):
#   docker build -f deploy/Dockerfile -t branchlab-site .
# TLS and the public hostname are handled upstream by nginx-proxy-manager;
# this container just serves plain HTTP on :80 on the shared `npm` network.
FROM nginx:1.30-alpine

# Install the Alpine security fixes released after the base image was built.
RUN apk upgrade --no-cache

COPY deploy/nginx.conf /etc/nginx/conf.d/default.conf
COPY dist/ /usr/share/nginx/html/
