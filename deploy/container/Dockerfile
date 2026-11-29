FROM node:22-alpine AS builder
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --ignore-scripts
COPY www/spot ./www/spot
COPY worker ./worker
RUN npx tsc --target es2022 --module esnext --moduleResolution bundler --lib es2022,dom --strict --skipLibCheck \
    www/spot/delivery-verify.ts worker/git-provider.ts worker/request-body.ts worker/delivery-relay.ts

FROM node:22-alpine
WORKDIR /app
ENV PORT=8080
ENV BLOB_DIR=/data/blobs
ENV DB_PATH=/data/delivery.sqlite
VOLUME ["/data"]
COPY package.json ./
COPY --from=builder /app/www/spot/delivery-verify.js ./www/spot/delivery-verify.js
COPY --from=builder /app/worker/*.js ./worker/
COPY deploy/container/server.mjs ./deploy/container/server.mjs
EXPOSE 8080
CMD ["node", "deploy/container/server.mjs"]
